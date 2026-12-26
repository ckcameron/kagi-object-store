// SPDX-License-Identifier: CC-BY-NC-SA-4.0
//! Route client requests to the known Raft leader without changing their public origin.
//! The leader runs the ordinary HTTP/S3 auth and ACL handlers on the original request.
use crate::*;
use axum::{
    body::Body,
    extract::Request,
    http::{header, HeaderMap, Method, Uri},
    middleware::Next,
};
use futures_util::StreamExt;

const HOP: &str = "x-kagi-leader-forwarded";
const PROXY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// Explicitly list metadata-dependent paths. Local observability, disk controls,
/// identity resolution and all authenticated internal RPCs never enter the proxy.
fn needs_leader(path: &str, method: &Method) -> bool {
    [
        "/v1/object/",
        "/v1/object-version/",
        "/v1/object-versions/",
        "/v1/metadata/",
        "/v1/fs/mkdir/",
        "/v1/fs/acl/",
        "/v1/fs/reconstruct/",
        "/v1/snapshots/",
        "/v1/volumes/",
        "/v1/capacity/",
        "/v1/repair/",
        "/v1/scrub/",
        "/ui/api/object/",
        "/ui/api/object-data/",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
        || matches!(
            path,
            "/v1/raft/membership"
                | "/v1/pq/keys"
                | "/v1/pq/rotate"
                | "/v1/pq/revoke"
                | "/v1/snapshots"
                | "/v1/volumes"
                | "/v1/capacity"
                | "/ui/api/objects"
                | "/ui/api/buckets"
        )
        || (*method == Method::POST
            && matches!(
                path,
                "/ui/api/cluster/membership"
                    | "/ui/api/cluster/capacity"
                    | "/ui/api/cluster/rebalance"
                    | "/ui/api/cluster/repair"
                    | "/ui/api/cluster/scrub"
            ))
}

fn unavailable(message: &'static str) -> Response {
    unavailable_for(false, message)
}

fn unavailable_for(s3: bool, message: &'static str) -> Response {
    if s3 {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [
                (header::RETRY_AFTER, "1"),
                (header::CACHE_CONTROL, "no-store"),
                (header::CONTENT_TYPE, "application/xml"),
            ],
            format!("<Error><Code>ServiceUnavailable</Code><Message>{message}</Message></Error>"),
        )
            .into_response();
    }
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [
            (header::RETRY_AFTER, "1"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Json(serde_json::json!({"error":message})),
    )
        .into_response()
}

/// This header means the request was rejected before it reached a handler or
/// was forwarded. It is deliberately absent from transport errors and errors
/// after an operation may have been admitted; clients must not replay those.
pub(crate) const ADMISSION_HEADER: &str = "x-kagi-request-admission";

pub(crate) fn not_admitted(message: &'static str) -> Response {
    not_admitted_for(false, message)
}

fn not_admitted_for(s3: bool, message: &'static str) -> Response {
    let mut response = unavailable_for(s3, message);
    response.headers_mut().insert(
        ADMISSION_HEADER,
        header::HeaderValue::from_static("rejected"),
    );
    response
}

/// Only configured authorities can receive client credentials. Plaintext is
/// restricted to explicit loopback-only development nodes without TLS.
fn endpoint(raw: &str, tls: bool) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(raw).ok()?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
        || url.host().is_none()
    {
        return None;
    }
    match url.scheme() {
        "https" => Some(url),
        "http"
            if !tls
                && url.host_str().is_some_and(|host| {
                    host.trim_matches(['[', ']'])
                        .parse::<std::net::IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback())
                }) =>
        {
            Some(url)
        }
        _ => None,
    }
}

fn target_url(base: &reqwest::Url, uri: &Uri) -> Option<reqwest::Url> {
    let path_and_query = uri.path_and_query()?.as_str();
    // Do not use URL joining: // or an absolute URI must never override the
    // configured peer authority. Reject URL normalization rather than changing
    // an object key or invalidating a SigV4 canonical URI.
    if !path_and_query.starts_with('/') || path_and_query.starts_with("//") {
        return None;
    }
    let target = reqwest::Url::parse(&format!(
        "{}{}",
        base.as_str().trim_end_matches('/'),
        path_and_query
    ))
    .ok()?;
    if target.origin() != base.origin()
        || target.path() != uri.path()
        || target.query() != uri.query()
    {
        return None;
    }
    Some(target)
}

fn strip_hop_headers(headers: &mut HeaderMap) {
    let nominated: Vec<_> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| header::HeaderName::from_bytes(name.trim().as_bytes()).ok())
        .collect();
    for name in nominated {
        headers.remove(name);
    }
    for name in [
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "proxy-connection",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ] {
        headers.remove(name);
    }
}

async fn leader_endpoint(
    st: &V6State,
    s: &raftmeta::RaftStatus,
    s3: Option<&s3::Config>,
) -> Option<reqwest::Url> {
    // A candidate's cached leader may belong to a previous term.
    if !matches!(s.role, raftmeta::Role::Follower) {
        return None;
    }
    let id = s.leader.as_deref()?;
    if id == s.node_id || !st.meta.membership().await.voters.contains_key(id) {
        return None;
    }
    let host = st.data.cfg.hosts.iter().find(|host| host.id == id)?;
    let tls = st.node_config.tls.is_some();
    let mut base = endpoint(&host.endpoint, tls)?;
    if let Some(config) = s3 {
        if let Some(override_endpoint) = config.peer_endpoints.get(id) {
            let advertised = endpoint(override_endpoint, tls)?;
            return (advertised.host() == base.host()).then_some(advertised);
        }
        let listen: std::net::SocketAddr = config.listen.parse().ok()?;
        if listen.port() == 0 {
            return None;
        }
        base.set_port(Some(listen.port())).ok()?;
    }
    Some(base)
}

// The forwarded variant carries a complete response (including successful
// upstream replies); box it so the local-request result stays compact.
fn forwarded(response: Response) -> std::result::Result<Request, Box<Response>> {
    Err(Box::new(response))
}

/// Returns the original request on the local leader. Otherwise completes one
/// transparent hop. No retry after transmission (the leader could have committed
/// a non-idempotent write before its response was lost).
pub(crate) async fn route(
    st: &V6State,
    request: Request,
    s3: Option<&s3::Config>,
) -> std::result::Result<Request, Box<Response>> {
    let status = st.meta.status().await;
    if matches!(status.role, raftmeta::Role::Leader) {
        return Ok(request);
    }
    if request.headers().contains_key(HOP) {
        return forwarded(not_admitted_for(
            s3.is_some(),
            "Raft leadership changed while routing; retry the original endpoint",
        ));
    }
    let Some(base) = leader_endpoint(st, &status, s3).await else {
        return forwarded(not_admitted_for(
            s3.is_some(),
            "No routable Raft leader; wait for metadata quorum",
        ));
    };
    let Ok(_admission) = st.routing_admission.clone().try_acquire_owned() else {
        return forwarded(not_admitted_for(
            s3.is_some(),
            "Leader forwarding is busy; retry later",
        ));
    };
    let (parts, body) = request.into_parts();
    // Native Axum handlers use the 2 MiB default bound, and the console data
    // route explicitly allows 16 MiB. S3 allows the configured decoded object
    // size plus bounded transfer framing overhead.
    let limit = if let Some(config) = s3 {
        config
            .max_object_bytes
            .saturating_mul(2)
            .saturating_add(1024 * 1024)
    } else if parts.uri.path().starts_with("/ui/api/object-data/") {
        CONSOLE_OBJECT_LIMIT
    } else {
        2 * 1024 * 1024
    };
    if parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|n| n > limit as u64)
    {
        return forwarded(StatusCode::PAYLOAD_TOO_LARGE.into_response());
    }
    let mut remaining = limit;
    let body = body.into_data_stream().map(move |chunk| {
        let chunk = chunk.map_err(std::io::Error::other)?;
        remaining = remaining
            .checked_sub(chunk.len())
            .ok_or_else(|| std::io::Error::other("leader forwarding request size exceeded"))?;
        Ok::<_, std::io::Error>(chunk)
    });
    let Some(url) = target_url(&base, &parts.uri) else {
        return forwarded(
            (
                StatusCode::BAD_REQUEST,
                "Request URI cannot be forwarded unchanged",
            )
                .into_response(),
        );
    };
    // An HTTP trailer cannot be represented by reqwest's data stream. Reject
    // advertised HTTP trailers, rather than silently changing a signed request.
    // S3 aws-chunked content-encoding trailers are part of the body and preserved.
    if parts.headers.contains_key(header::TRAILER) {
        return forwarded(
            (
                StatusCode::NOT_IMPLEMENTED,
                "HTTP request trailers are not supported by leader forwarding",
            )
                .into_response(),
        );
    }
    let mut headers = parts.headers;
    // SigV4 signs Host. Preserve it; the target URL controls the TLS destination.
    if !headers.contains_key(header::HOST) {
        if let Some(authority) = parts.uri.authority() {
            if let Ok(host) = header::HeaderValue::from_str(authority.as_str()) {
                headers.insert(header::HOST, host);
            }
        }
    }
    if s3.is_some() && !headers.contains_key(header::HOST) {
        return forwarded(
            (
                StatusCode::BAD_REQUEST,
                "S3 forwarding requires the signed Host",
            )
                .into_response(),
        );
    }
    strip_hop_headers(&mut headers);
    headers.insert(HOP, header::HeaderValue::from_static("1"));
    let response = st
        .routing_client
        .request(parts.method, url)
        .headers(headers)
        .timeout(PROXY_TIMEOUT)
        .body(reqwest::Body::wrap_stream(body))
        .send()
        .await;
    let Ok(response) = response else {
        return forwarded(unavailable_for(
            s3.is_some(),
            "Raft leader connection failed; operation outcome may be unknown",
        ));
    };
    if response.status() == StatusCode::TEMPORARY_REDIRECT {
        return forwarded(unavailable_for(
            s3.is_some(),
            "Raft leadership changed; retry the original endpoint",
        ));
    }
    let status = response.status();
    let mut headers = response.headers().clone();
    strip_hop_headers(&mut headers);
    let output = response.bytes_stream().map(move |chunk| {
        let _permit = &_admission;
        chunk
    });
    let mut result = Response::new(Body::from_stream(output));
    *result.status_mut() = status;
    *result.headers_mut() = headers;
    forwarded(result)
}

pub(crate) async fn middleware(
    State(st): State<V6State>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    if !needs_leader(path, request.method()) {
        return next.run(request).await;
    }
    // Console credentials are checked on the receiving node *and* on the leader.
    // Native requests have already passed the local configured security gate.
    if path.starts_with("/ui/api/") {
        if !st.web_console.enabled {
            return StatusCode::NOT_FOUND.into_response();
        }
        let admin = !matches!(*request.method(), Method::GET | Method::HEAD);
        if console_auth(&st, request.headers(), admin).is_none() {
            return webui::unauthorized();
        }
    }
    match route(&st, request, None).await {
        Ok(request) => {
            // Metadata reads must also confirm a voting quorum; an isolated
            // former leader may not answer from a stale local snapshot.
            if matches!(*request.method(), Method::GET | Method::HEAD) {
                let index = st.meta.status().await.commit_index;
                let barrier = tokio::time::timeout(
                    std::time::Duration::from_secs(10),
                    st.meta.linearizable_barrier(index),
                )
                .await;
                if !matches!(barrier, Ok(Ok(()))) {
                    return unavailable(
                        "Metadata read quorum unavailable; retry after leader recovery",
                    );
                }
            }
            let response = next.run(request).await;
            if response.status() == StatusCode::TEMPORARY_REDIRECT {
                unavailable("Raft leadership changed; retry the original endpoint")
            } else {
                response
            }
        }
        Err(response) => *response,
    }
}

#[cfg(test)]
pub(crate) async fn configure_follower(st: &mut V6State, address: &str) {
    let mut node = (*st.node_config).clone();
    node.tls = None;
    st.node_config = Arc::new(node);
    let mut config = (*st.data.cfg).clone();
    let mut peer = config.hosts[0].clone();
    peer.id = "routing-leader".into();
    peer.endpoint = address.into();
    config.hosts.push(peer);
    st.data.cfg = Arc::new(config);
    let mut membership = st.meta.membership().await;
    membership.voters.insert(
        "routing-leader".into(),
        RaftPeer {
            id: "routing-leader".into(),
            endpoint: address.into(),
            site: None,
            rack: None,
            pq_public_key_b64: None,
        },
    );
    st.meta
        .store
        .apply(1, MetadataCommand::FinalizeMembership { membership })
        .await
        .unwrap();
    assert!(
        st.meta
            .append_entries(AppendRequest {
                term: 1,
                leader_id: "routing-leader".into(),
                prev_log_index: 0,
                prev_log_term: 0,
                entries: vec![],
                leader_commit: 0
            })
            .await
            .unwrap()
            .success
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn native_forwarding_preserves_method_body_query_and_auth_and_stops_loops() {
        let (mut st, root) = crate::security_integration_tests::fixture().await;
        let no_leader = Request::builder()
            .uri("/v1/object/a")
            .body(Body::empty())
            .unwrap();
        let not_admitted_response = route(&st, no_leader, None).await.unwrap_err();
        assert_eq!(
            not_admitted_response.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            not_admitted_response.headers()[ADMISSION_HEADER],
            "rejected"
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        configure_follower(&mut st, &address).await;
        let handler = |request: Request| async move {
            let (parts, body) = request.into_parts();
            if parts.uri.path() == "/v1/object/transition" {
                return StatusCode::TEMPORARY_REDIRECT.into_response();
            }
            if parts.uri.path() == "/v1/object/uncertain" {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            if parts.uri.path() == "/v1/object/rejected" {
                return not_admitted("test admission rejection from the upstream leader");
            }
            assert_eq!(parts.method, Method::PUT);
            assert_eq!(
                parts.uri.path_and_query().unwrap().as_str(),
                "/v1/object/a%2Fb?x=1"
            );
            assert_eq!(parts.headers[header::AUTHORIZATION], "Basic test-token");
            assert_eq!(parts.headers[header::HOST], "original.example");
            assert!(!parts.headers.contains_key("x-kagi-join-key"));
            assert_eq!(parts.headers[HOP], "1");
            let bytes = axum::body::to_bytes(body, 1024).await.unwrap();
            assert_eq!(&bytes[..], b"unchanged");
            (StatusCode::CREATED, "committed").into_response()
        };
        let server = tokio::spawn(async move {
            axum::serve(listener, Router::new().fallback(handler))
                .await
                .unwrap();
        });
        let request = Request::builder()
            .method(Method::PUT)
            .uri("/v1/object/a%2Fb?x=1")
            .header(header::AUTHORIZATION, "Basic test-token")
            .header(header::HOST, "original.example")
            .body(Body::from("unchanged"))
            .unwrap();
        let response = route(&st, request, None).await.unwrap_err();
        assert_eq!(response.status(), StatusCode::CREATED);
        assert_eq!(
            &axum::body::to_bytes((*response).into_body(), 1024)
                .await
                .unwrap()[..],
            b"committed"
        );
        let transition = Request::builder()
            .uri("/v1/object/transition")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            route(&st, transition, None).await.unwrap_err().status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        let uncertain = Request::builder()
            .method(Method::DELETE)
            .uri("/v1/object/uncertain")
            .body(Body::empty())
            .unwrap();
        let response = route(&st, uncertain, None).await.unwrap_err();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(!response.headers().contains_key(ADMISSION_HEADER));
        let rejected = Request::builder()
            .method(Method::DELETE)
            .uri("/v1/object/rejected")
            .body(Body::empty())
            .unwrap();
        let response = route(&st, rejected, None).await.unwrap_err();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()[ADMISSION_HEADER], "rejected");
        let forwarded = Request::builder()
            .uri("/v1/object/a")
            .header(HOP, "1")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            route(&st, forwarded, None).await.unwrap_err().status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        let oversized = Request::builder()
            .method(Method::PUT)
            .uri("/v1/object/a")
            .header(header::CONTENT_LENGTH, 3 * 1024 * 1024)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            route(&st, oversized, None).await.unwrap_err().status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        server.abort();
        drop(st);
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn follower_console_object_put_get_delete_use_same_origin_and_real_leader_auth() {
        let (mut leader, leader_root) = crate::security_integration_tests::fixture().await;
        let mut cluster = (*leader.data.cfg).clone();
        cluster.replication = 1;
        cluster.write_quorum = 1;
        cluster.chunk_replicas = 1;
        cluster.erasure = None;
        cluster.hosts.truncate(1);
        cluster.hosts[0].id = leader.data.local_host.clone();
        cluster.hosts[0].disks.truncate(1);
        leader.data.cfg = Arc::new(cluster);
        webui::upsert_user(
            &leader.web_console.userdb,
            "admin",
            "test-admin-password",
            ConsoleRole::Admin,
        )
        .unwrap();
        let election = tokio::spawn(leader.meta.clone().run());
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !leader.meta.is_leader().await {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();

        let app = |st: V6State| {
            Router::new()
                .route(
                    "/ui/api/object-data/*key",
                    get(ui_object_data_get)
                        .put(ui_object_data_put)
                        .delete(ui_object_data_delete),
                )
                .with_state(st.clone())
                .layer(axum::middleware::from_fn_with_state(st.clone(), middleware))
                .layer(axum::middleware::from_fn_with_state(
                    st,
                    runtime_security::gate,
                ))
        };
        let leader_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let leader_url = format!("http://{}", leader_listener.local_addr().unwrap());
        let leader_router = app(leader.clone());
        let leader_server =
            tokio::spawn(async move { axum::serve(leader_listener, leader_router).await.unwrap() });

        let (mut follower, follower_root) = crate::security_integration_tests::fixture().await;
        configure_follower(&mut follower, &leader_url).await;
        webui::upsert_user(
            &follower.web_console.userdb,
            "admin",
            "test-admin-password",
            ConsoleRole::Admin,
        )
        .unwrap();
        webui::upsert_user(
            &follower.web_console.userdb,
            "follower-only",
            "test-admin-password",
            ConsoleRole::Admin,
        )
        .unwrap();
        let follower_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let follower_url = format!("http://{}", follower_listener.local_addr().unwrap());
        let follower_router = app(follower.clone());
        let follower_server = tokio::spawn(async move {
            axum::serve(follower_listener, follower_router)
                .await
                .unwrap()
        });
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let url = format!("{follower_url}/ui/api/object-data/forwarded%2Bui");
        let data = Bytes::from_static(b"\0binary payload\xff");
        assert_eq!(
            client.get(&url).send().await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            client
                .get(&url)
                .basic_auth("follower-only", Some("test-admin-password"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let put = client
            .put(&url)
            .basic_auth("admin", Some("test-admin-password"))
            .body(data.clone())
            .send()
            .await
            .unwrap();
        assert!(put.status().is_success(), "{}", put.text().await.unwrap());
        assert!(put.headers().get(header::LOCATION).is_none());
        let download = client
            .get(&url)
            .basic_auth("admin", Some("test-admin-password"))
            .send()
            .await
            .unwrap();
        assert_eq!(download.status(), StatusCode::OK);
        assert_eq!(
            download.headers()[header::CONTENT_TYPE],
            "application/octet-stream"
        );
        assert_eq!(
            download.headers()[header::CONTENT_DISPOSITION],
            "attachment"
        );
        assert!(download.headers().get(header::LOCATION).is_none());
        assert_eq!(download.bytes().await.unwrap(), data);
        let deleted = client
            .delete(&url)
            .basic_auth("admin", Some("test-admin-password"))
            .send()
            .await
            .unwrap();
        assert!(deleted.status().is_success());
        assert!(deleted.headers().get(header::LOCATION).is_none());
        assert_eq!(
            client
                .get(&url)
                .basic_auth("admin", Some("test-admin-password"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        let recovery = console_leader_response(StatusCode::TEMPORARY_REDIRECT.into_response());
        assert_eq!(recovery.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(recovery.headers()[header::RETRY_AFTER], "1");
        let message = axum::body::to_bytes(recovery.into_body(), 1024)
            .await
            .unwrap();
        assert!(!String::from_utf8_lossy(&message).contains("Open the current Raft leader"));
        leader_server.abort();
        follower_server.abort();
        election.abort();
        drop(leader);
        drop(follower);
        fs::remove_dir_all(leader_root).unwrap();
        fs::remove_dir_all(follower_root).unwrap();
    }

    #[test]
    fn only_metadata_routes_are_proxied_and_authority_cannot_change() {
        assert!(needs_leader("/v1/object/a", &Method::PUT));
        assert!(needs_leader("/ui/api/cluster/scrub", &Method::POST));
        assert!(needs_leader("/v1/object-versions/a", &Method::GET));
        for path in [
            "/v1/raft/status",
            "/v1/health",
            "/ui/api/cluster",
            "/ui/api/telemetry",
            "/internal/v1/raft/append",
        ] {
            assert!(!needs_leader(path, &Method::GET));
        }
        let base = endpoint("https://configured.example:7400", true).unwrap();
        assert_eq!(
            target_url(&base, &"/v1/object/a%2Fb?x=%2B".parse().unwrap())
                .unwrap()
                .as_str(),
            "https://configured.example:7400/v1/object/a%2Fb?x=%2B"
        );
        assert!(target_url(&base, &"//attacker.example/key".parse().unwrap()).is_none());
        assert!(target_url(&base, &"/a/../b".parse().unwrap()).is_none());
        assert!(endpoint("http://configured.example", true).is_none());
        assert!(endpoint("https://x.example/path", true).is_none());
    }
}
