# SPDX-License-Identifier: CC-BY-NC-SA-4.0
"""Pure configuration and ownership tests; real engine tests run in CI."""
import io
import urllib.error
import importlib.machinery
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
loader = importlib.machinery.SourceFileLoader("kagi_demo", str(ROOT / "scripts/kagi-demo"))
spec = importlib.util.spec_from_loader(loader.name, loader)
demo = importlib.util.module_from_spec(spec)
loader.exec_module(demo)


class DemoTest(unittest.TestCase):
    def plan(self):
        return {"salt": 417, "protection": {"type": "reed_solomon", "k": 2, "m": 4},
                "chunk_replicas": 1,
                "disks": [{"host": f"custom.host.{i}", "id": f"d{i}-{j}",
                           "site": f"site{i}", "rack": f"rack{i}", "networks": [f"net{i}"]}
                          for i in range(6) for j in range(6)]}

    def test_default_topology(self):
        c = demo.make_config("node1", "demo", "key", "hash", "meta")
        hosts = c["cluster"]["hosts"]
        self.assertEqual(len(hosts), 6)  # Explicit legacy --unplanned topology.
        self.assertTrue(all(len(h["disks"]) == 6 for h in hosts))
        self.assertTrue(all(d["storage_kind"] == "directory" and d["capacity_bytes"] == 4194304
                            for h in hosts for d in h["disks"]))
        self.assertEqual(len(c["metadata"]["peers"]), 5)
        self.assertEqual(len(c["post_quantum"]["peer_public_keys"]), 5)
        self.assertTrue(c["post_quantum"]["required"])
        self.assertEqual(c["web_console"]["object_unix_identities"],
                         {"admin": {"uid": 1000, "gids": [1000]}})

    def test_full_default_and_portable_opt_out(self):
        for profile in ("full", "portable"):
            with tempfile.TemporaryDirectory() as temporary:
                state = Path(temporary) / "demo"
                example = demo.Demo(state, 10) if profile == "full" else demo.Demo(state, 10, build_profile=profile)
                with patch.object(demo, "command", side_effect=RuntimeError("stop after build invocation")) as cmd:
                    with self.assertRaisesRegex(RuntimeError, "stop after build invocation"):
                        example.up()
                    self.assertIn(f"KAGI_BUILD_PROFILE={profile}", cmd.call_args.args)

    def test_engine_selection(self):
        with patch.object(demo.shutil, "which", return_value="/usr/bin/docker"), \
             patch.object(demo, "output", return_value="podman version 5.4.2"):
            self.assertEqual(demo.choose_engine("auto"), "podman")
        with patch.object(demo.shutil, "which", return_value="/usr/bin/docker"), \
             patch.object(demo, "docker_endpoint", return_value="unix:///run/user/1000/podman/podman.sock"), \
             patch.object(demo, "output", return_value="Docker version 28.0"):
            self.assertEqual(demo.choose_engine("auto"), "podman")
        with patch.object(demo.shutil, "which", return_value="/usr/bin/docker"), \
             patch.object(demo, "docker_endpoint", return_value="unix:///var/run/docker.sock"), \
             patch.object(demo, "output", side_effect=["Docker version 28.0", '{"Platform":{"Name":"Docker Engine"}}']):
            self.assertEqual(demo.choose_engine("auto"), "docker")
        with patch.object(demo.shutil, "which", return_value="/usr/bin/docker"), \
             patch.object(demo, "docker_endpoint", return_value="ssh://another-host"), \
             patch.object(demo, "output", return_value="Docker version 28.0"):
            with self.assertRaisesRegex(RuntimeError, "remote Docker"):
                demo.choose_engine("auto")
        with patch.object(demo.shutil, "which", side_effect=lambda name: "/usr/bin/podman" if name == "podman" else None):
            self.assertEqual(demo.choose_engine("auto"), "podman")

    def test_default_console_admin_provisioning_and_legacy_marker(self):
        with tempfile.TemporaryDirectory() as temporary:
            state = Path(temporary)
            example = demo.Demo(state, 10)
            self.assertEqual(example.console_user, "admin")
            (state / "password").write_text("generated-test-password")
            with patch.object(example, "init_container") as init:
                example.create_console_admin(state)
                init.assert_called_once_with(
                    "/usr/local/bin/kagi-cluster-host", "--config", "/demo/node.yaml",
                    "web-user-add", "admin", "--role", "admin", "--password-file",
                    "/demo/password", mount=state)
            self.assertFalse((state / "password").exists())
            marker = {"version": 1, "project": "kagi-demo-0123456789abcdef"}
            demo.write_json(state / demo.MARKER, marker)
            self.assertEqual(example.load().console_user, "demo")
            demo.write_json(state / demo.MARKER, {**marker, "console_user": "admin"})
            self.assertEqual(example.load().console_user, "admin")

    def test_admin_probe_requires_admin_authorization(self):
        with tempfile.TemporaryDirectory() as temporary:
            state = Path(temporary)
            example = demo.Demo(state, 10)
            (state / "password").write_text("generated-test-password")
            endpoint = "https://127.0.0.1:12345"
            def error(code, body=b""):
                return urllib.error.HTTPError(endpoint, code, "test", {}, io.BytesIO(body))
            with patch.object(example, "request", side_effect=[
                error(401), b"<html>console</html>", error(401),
                error(404, b"disk is not configured on this node")
            ]) as request:
                example.check_console_admin({"node1": endpoint})
                self.assertEqual(request.call_args_list[1].kwargs["auth"], ("admin", "generated-test-password"))
                self.assertEqual(request.call_args_list[3].kwargs["auth"], ("admin", "generated-test-password"))
                self.assertNotIn("auth", request.call_args_list[2].kwargs)
                self.assertEqual(request.call_args_list[3].args[2:], ("POST", b"{}"))
            with patch.object(example, "request", side_effect=[
                error(401), b"<html>console</html>", error(401), error(401)
            ]):
                with self.assertRaisesRegex(RuntimeError, "admin authorization failed"):
                    example.check_console_admin({"node1": endpoint})

    def test_native_podman_build_and_marker(self):
        with tempfile.TemporaryDirectory() as temporary:
            state = Path(temporary) / "demo"
            example = demo.Demo(state, 10, engine="podman")
            with patch.object(demo, "command", side_effect=RuntimeError("stop after build")) as cmd:
                with self.assertRaisesRegex(RuntimeError, "stop after build"):
                    example.up()
                self.assertEqual(cmd.call_args.args[:4], ("podman", "--remote=false", "build", "--layers"))
                self.assertIn("KAGI_BUILD_PROFILE=full", cmd.call_args.args)
                self.assertIn(f"localhost/{example.project}", cmd.call_args.args)
            self.assertEqual(demo.Demo(state, 10).load().engine, "podman")
            self.assertEqual(demo.Demo(state, 10).load().console_user, "admin")

    def test_native_podman_node_and_init_arguments(self):
        state = Path("/tmp/kagi-demo-test")
        example = demo.Demo(state, 10, engine="podman")
        example.project = "kagi-demo-0123456789abcdef"
        example.rootless = True
        with patch.object(demo, "command") as cmd:
            example.init_container("/bin/sh", "test")
            args = cmd.call_args.args
            self.assertEqual(args[:3], ("podman", "--remote=false", "run"))
            self.assertIn("--userns=keep-id", args)
            self.assertIn("none", args)
            self.assertIn("type=bind,source=/tmp/kagi-demo-test,target=/demo,relabel=private", args)
            cmd.reset_mock()
            example.start_nodes()
            self.assertEqual(len(cmd.call_args_list), 7)
            self.assertIn(f"{demo.LABEL}={example.project}", cmd.call_args_list[0].args)
            for node, call in zip(demo.NODES, cmd.call_args_list[1:]):
                args = call.args
                self.assertEqual(args[:3], ("podman", "--remote=false", "run"))
                self.assertIn("127.0.0.1::7400/tcp", args)
                self.assertIn("127.0.0.1::7401/tcp", args)
                self.assertIn("--userns=keep-id", args)
                self.assertIn(node, args)
                self.assertIn(f"{demo.LABEL}={example.project}", args)
                self.assertIn("ALL", args)
                self.assertIn("no-new-privileges", args)
                self.assertNotIn("--privileged", args)

    def test_native_podman_cleanup_only_marked_resources(self):
        with tempfile.TemporaryDirectory() as temporary:
            state = Path(temporary) / "demo"
            state.mkdir()
            project = "kagi-demo-0123456789abcdef"
            demo.write_json(state / demo.MARKER, {"version": 1, "project": project, "engine": "podman"})
            example = demo.Demo(state, 10)
            with patch.object(demo, "output", side_effect=["owned1\nowned2", f"{project}-demo\nother", "image-id"]) as out, \
                 patch.object(demo, "command") as cmd:
                example.down()
                self.assertEqual(cmd.call_args_list[0].args, ("podman", "--remote=false", "rm", "-f", "owned1", "owned2"))
                self.assertEqual(cmd.call_args_list[1].args, ("podman", "--remote=false", "network", "rm", f"{project}-demo"))
                self.assertEqual(cmd.call_args_list[2].args, ("podman", "--remote=false", "image", "rm", f"localhost/{project}"))
                self.assertIn(f"label={demo.LABEL}={project}", out.call_args_list[0].args)
                self.assertIn(f"label={demo.LABEL}={project}", out.call_args_list[1].args)
            self.assertFalse(state.exists())

    def test_plan_keeps_ids_domains_and_geometry(self):
        plan = self.plan()
        hosts = demo.planned_hosts(plan)
        c = demo.make_config("node1", "demo", "new-key", "new-hash", "meta", hosts, plan)
        self.assertEqual(c["cluster"]["placement_plan"], plan)
        self.assertEqual(c["cluster"]["placement_salt"], 417)
        self.assertEqual(c["local_host"], "custom.host.0")
        self.assertEqual(c["cluster"]["hosts"][0]["endpoint"], "https://node1:7400")
        self.assertEqual(c["cluster"]["erasure"], {"backend": "cpu"})
        self.assertNotIn("chunk_replicas", c["cluster"])
        self.assertEqual(c["post_quantum"]["peer_public_keys"]["custom.host.1"], "/demo/pki/node2.pub")
        self.assertEqual(c["join_key_b64"], "new-key")

    def test_unsafe_disk_id_rejected(self):
        plan = self.plan()
        plan["disks"][0]["id"] = "../outside"
        with self.assertRaises(RuntimeError):
            demo.planned_hosts(plan)

    def test_no_adoption_or_removal_of_unowned_directory(self):
        with tempfile.TemporaryDirectory() as temporary:
            state = Path(temporary)
            (state / "keep").write_text("untouched")
            with patch.object(demo, "command") as cmd:
                with self.assertRaises(RuntimeError):
                    demo.Demo(state, 10).down()
                cmd.assert_not_called()
            self.assertEqual((state / "keep").read_text(), "untouched")

    def test_compose_loopback_and_unprivileged(self):
        state = Path("/tmp/kagi-demo-test")
        config = demo.compose_config(state, "kagi-demo-0123456789abcdef")
        for node, service in config["services"].items():
            self.assertEqual(len(service["ports"]), 2)
            self.assertTrue(all(port["host_ip"] == "127.0.0.1" for port in service["ports"]))
            self.assertEqual(service["volumes"][0]["source"], str(state / node))
            self.assertEqual(service["cap_drop"], ["ALL"])
            self.assertNotIn("privileged", service)
            self.assertEqual(service["pull_policy"], "never")


    def test_bundled_failure_budget_retains_majority(self):
        bundled = json.loads((ROOT / "deploy/demo/topology.json").read_text())
        layout = bundled["topology"]
        hosts = layout["hosts"]
        self.assertEqual(len(hosts), 7)
        self.assertEqual(len(layout["disks"]), 42)
        self.assertEqual(len({h["site"] for h in hosts}), 7)
        self.assertEqual(len({h["rack"] for h in hosts}), 7)
        self.assertTrue(all(len(h["networks"]) == 2 for h in hosts))
        budget = bundled["policies"]["default"]["tolerate"]
        remaining = len(hosts) - sum(budget[k] for k in ("sites", "racks", "hosts"))
        self.assertGreaterEqual(remaining, len(hosts) // 2 + 1)
        self.assertEqual(budget["networks"], 1)

    def test_s3_credentials_private_and_scoped(self):
        with tempfile.TemporaryDirectory() as temporary:
            state = Path(temporary)
            example = demo.Demo(state, 10)
            access, secret = example.create_s3_credentials()
            path = state / "s3-client.curl"
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            self.assertIn(access + ":" + secret, path.read_text())
            self.assertIn("aws:amz:us-east-1:s3", path.read_text())
            c = demo.make_config("node1", "demo", "join", "hash", "meta", s3_credentials=(access, secret))
            credential = c["s3"]["credentials"][access]
            self.assertEqual(credential["secret_key"], secret)
            self.assertEqual(credential["buckets"], ["kagi-demo"])
            self.assertEqual(credential["uid"], 1000)
            self.assertNotEqual(secret, "join")

    def test_s3_bucket_retries_503_on_reobserved_leader(self):
        example = demo.Demo(Path("/tmp/kagi-demo-test"), 10)
        native = {"node1": "https://127.0.0.1:12345", "node2": "https://127.0.0.1:12346"}
        s3 = {"node1": "https://127.0.0.1:12347", "node2": "https://127.0.0.1:12348"}
        owned = b'<Error xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Code>BucketAlreadyOwnedByYou</Code></Error>'
        with patch.object(example, "endpoints", return_value=s3), \
             patch.object(example, "ready", return_value=("node2", native)) as ready, \
             patch.object(example, "s3_request", side_effect=[(503, b""), (409, owned)]) as signed, \
             patch.object(demo.time, "sleep"):
            self.assertEqual(example.s3_create_bucket("node1", native), ("node2", native, s3["node2"]))
            self.assertEqual(signed.call_count, 2)
            self.assertEqual(signed.call_args_list[0].args, (s3["node1"], "/kagi-demo", "PUT"))
            self.assertEqual(signed.call_args_list[1].args, (s3["node2"], "/kagi-demo", "PUT"))
            self.assertEqual(ready.call_count, 1)
            self.assertLessEqual(ready.call_args.kwargs["timeout"], 10)

    def test_s3_bucket_fails_fast_or_exhausts_503_retries(self):
        example = demo.Demo(Path("/tmp/kagi-demo-test"), 10)
        endpoint = "https://127.0.0.1:12345"
        endpoints = {"node1": endpoint}
        for code, body, expected_calls in [
            (403, b"", 1), (409, b"<Error><Code>BucketAlreadyExists</Code></Error>", 1),
            (409, b"malformed", 1), (503, b"", 4),
        ]:
            with self.subTest(code=code, body=body), \
                 patch.object(example, "endpoints", return_value=endpoints), \
                 patch.object(example, "ready", return_value=("node1", endpoints)) as ready, \
                 patch.object(example, "s3_request", return_value=(code, body)) as signed, \
                 patch.object(demo.time, "sleep"):
                with self.assertRaisesRegex(RuntimeError, f"HTTP {code}"):
                    example.s3_create_bucket("node1", endpoints)
                self.assertEqual(signed.call_count, expected_calls)
                self.assertEqual(ready.call_count, expected_calls - 1)

    def test_s3_smoke_uses_recovered_leader_and_does_not_retry_object_put(self):
        example = demo.Demo(Path("/tmp/kagi-demo-test"), 10)
        native = {"node1": "https://127.0.0.1:12345", "node2": "https://127.0.0.1:12346"}
        s3 = {"node1": "https://127.0.0.1:12347", "node2": "https://127.0.0.1:12348"}
        follower, recovered_leader = s3["node1"], s3["node2"]
        payload = b"Kagi authenticated S3 demo\n"
        denied = urllib.error.HTTPError(follower, 403, "unsigned", {}, None)
        with patch.object(example, "check_curl"), \
             patch.object(example, "s3_create_bucket", return_value=("node2", native, recovered_leader)), \
             patch.object(example, "endpoints", return_value=s3) as published, \
             patch.object(example, "request", side_effect=denied) as unsigned, \
             patch.object(example, "s3_request", side_effect=[(200, b""), (200, payload), (200, payload),
                                                              (204, b""), (404, b"")]) as signed:
            # The recovered leader is used for authoritative readback, but
            # the original signed PUT/GET/DELETE deliberately use the follower.
            self.assertEqual(example.s3_smoke("node1", native), ("node2", native))
            published.assert_called_once_with(demo.S3_PORT, allow_missing=True)
            unsigned.assert_called_once_with(follower, "/", timeout=10)
            self.assertEqual([call.args[0] for call in signed.call_args_list],
                             [follower, recovered_leader, follower, follower, follower])
            path = signed.call_args_list[0].args[1]
            self.assertTrue(path.startswith("/kagi-demo/smoke-"))
            self.assertEqual([call.args[1] for call in signed.call_args_list], [path] * 5)
            self.assertEqual(signed.call_args_list[0].args, (follower, path, "PUT", payload))
            self.assertEqual(signed.call_args_list[3].args, (follower, path, "DELETE"))
        with patch.object(example, "check_curl"), \
             patch.object(example, "s3_create_bucket", return_value=("node2", native, recovered_leader)), \
             patch.object(example, "endpoints", return_value=s3), \
             patch.object(example, "request", side_effect=denied), \
             patch.object(example, "s3_request", return_value=(503, b"")) as signed:
            with self.assertRaisesRegex(RuntimeError, "Authenticated S3 PUT failed: HTTP 503"):
                example.s3_smoke("node1", native)
            signed.assert_called_once()
            self.assertEqual(signed.call_args.args[0], follower)

    def test_s3_smoke_requires_published_follower(self):
        example = demo.Demo(Path("/tmp/kagi-demo-test"), 10)
        native = {"node1": "https://127.0.0.1:12345", "node2": "https://127.0.0.1:12346"}
        leader_endpoint = "https://127.0.0.1:12348"
        with patch.object(example, "check_curl"), \
             patch.object(example, "s3_create_bucket", return_value=("node2", native, leader_endpoint)), \
             patch.object(example, "endpoints", return_value={"node2": leader_endpoint}), \
             patch.object(example, "request") as unsigned, \
             patch.object(example, "s3_request") as signed:
            with self.assertRaisesRegex(RuntimeError, "No reachable nonleader S3 endpoint"):
                example.s3_smoke("node1", native)
            unsigned.assert_not_called()
            signed.assert_not_called()

    @staticmethod
    def smoke_http_error(endpoint, code, detail=b"", rejected=False):
        headers = {"x-kagi-request-admission": "rejected"} if rejected else {}
        return urllib.error.HTTPError(endpoint, code, "test", headers, io.BytesIO(detail))

    def test_transient_post_maintenance_read_stays_on_follower_and_never_retries_tasks(self):
        example = demo.Demo(Path("/tmp/kagi-demo-test"), 10)
        example.plan = {"protection": {"type": "reed_solomon", "k": 2, "m": 4}}
        endpoints = {h["id"]: f"https://127.0.0.1:{12340+i}" for i, h in enumerate(example.hosts.values())}
        first, second = list(endpoints)[:2]
        submitted = []
        reads = []
        data = b"maintenance must preserve these bytes"
        key = "welcome-demo-test"
        tasks = []

        def request(endpoint, path, method="GET", body=None, *, auth=None, **kwargs):
            if path == "/ui/api/cluster":
                if auth is None:
                    raise self.smoke_http_error(endpoint, 401)
                return json.dumps({
                    "can_admin": True, "raft": {"leader": first, "voters": list(endpoints),
                                                "quorum": len(endpoints)//2+1},
                    "storage_hosts": [], "layout": {"planned": True, "can_add_directory_disk": False,
                                                     "placement_epoch": 0},
                    "nodes": [{"node_id": node, "tasks": {"recent": tasks}} for node in endpoints],
                }).encode()
            if path.startswith("/ui/api/cluster/"):
                operation = path.rsplit("/",1)[-1]
                if auth is None:
                    raise self.smoke_http_error(endpoint, 401)
                if operation in ("membership","capacity","rebalance"):
                    raise self.smoke_http_error(endpoint, 409)
                self.assertEqual(method, "POST")
                submitted.append(operation)
                task = {"id": operation+"-task", "state": "completed", "completed_units": 1}
                tasks.append(task)
                return json.dumps({"id": task["id"]}).encode()
            self.assertEqual(path, "/v1/object/"+key)
            self.assertEqual(method,"GET")
            reads.append(endpoint)
            if len(reads) == 1:
                raise self.smoke_http_error(endpoint,503,b"metadata read quorum unavailable")
            return data

        with patch.object(demo, "read_text", return_value="test-password"), \
             patch.object(example, "request", side_effect=request), \
             patch.object(example, "ready", side_effect=[(first,endpoints),(first,endpoints),(second,endpoints)]), \
             patch.object(demo.time, "sleep"):
            self.assertEqual(example.check_cluster_management(endpoints[second],first,endpoints,key,data),
                             (second,endpoints))
        self.assertEqual(submitted,["scrub","repair"])
        self.assertEqual(reads,[endpoints[second],endpoints[first]])

    def test_follower_read_recovery_never_silently_falls_back_to_leader(self):
        example = demo.Demo(Path("/tmp/kagi-demo-test"), 10)
        endpoints = {"node1":"https://127.0.0.1:12345"}
        with patch.object(example,"request") as request:
            with self.assertRaisesRegex(RuntimeError,"No distinct follower"):
                example.committed_smoke_read("/v1/object/key","node1",endpoints,
                                             demo.time.monotonic()+10,via_follower=True)
            request.assert_not_called()

    def test_final_delete_rechecks_leadership_and_retries_only_explicit_rejection(self):
        example = demo.Demo(Path("/tmp/kagi-demo-test"), 10)
        endpoints = {"node1": "https://127.0.0.1:12345", "node2": "https://127.0.0.1:12346"}
        err = self.smoke_http_error(endpoints["node1"], 503, b"No routable leader", rejected=True)
        missing = self.smoke_http_error(endpoints["node1"], 404)
        with patch.object(example, "ready", side_effect=[("node2", endpoints), ("node1", endpoints)]) as ready, \
             patch.object(example, "request", side_effect=[b"manifest", err, b"", missing]) as request:
            self.assertEqual(example.finish_smoke_object("unique", "node1", endpoints, False),
                             ("node1", endpoints))
            self.assertEqual(ready.call_count, 2)
            self.assertEqual([call.args for call in request.call_args_list], [
                (endpoints["node2"], "/v1/metadata/unique"),
                (endpoints["node1"], "/v1/object/unique", "DELETE"),
                (endpoints["node2"], "/v1/object/unique", "DELETE"),
                (endpoints["node1"], "/v1/object/unique"),
            ])

    def test_ambiguous_delete_reconciles_metadata_without_replaying(self):
        example = demo.Demo(Path("/tmp/kagi-demo-test"), 10)
        endpoints = {"node1": "https://127.0.0.1:12345", "node2": "https://127.0.0.1:12346"}
        for metadata_missing in [True, False]:
            with self.subTest(metadata_missing=metadata_missing):
                err = self.smoke_http_error(endpoints["node2"], 503, b"commit barrier lost")
                metadata = [self.smoke_http_error(endpoints["node2"], 404)] if metadata_missing else [b"manifest"] * 3
                read_missing = self.smoke_http_error(endpoints["node2"], 404)
                with patch.object(example, "ready", side_effect=[("node1", endpoints)] + [("node2", endpoints)] * 3), \
                     patch.object(example, "request", side_effect=[b"manifest", err] + metadata + [read_missing]) as request, \
                     patch.object(demo.time, "sleep"):
                    if metadata_missing:
                        self.assertEqual(example.finish_smoke_object("unique", "node1", endpoints, False),
                                         ("node2", endpoints))
                        self.assertEqual(request.call_args_list[-1].args,
                                         (endpoints["node2"], "/v1/object/unique"))
                    else:
                        with self.assertRaisesRegex(RuntimeError, "commit barrier lost.*not replaying"):
                            example.finish_smoke_object("unique", "node1", endpoints, False)
                        self.assertEqual(request.call_count, 5)
                    self.assertEqual(request.call_args_list[2].args,
                                     (endpoints["node2"], "/v1/metadata/unique"))
                    self.assertEqual(sum(call.args[2:] == ("DELETE",) for call in request.call_args_list), 1)

    def test_ambiguous_delete_late_commit_is_observed_without_replay(self):
        example = demo.Demo(Path("/tmp/kagi-demo-test"), 10)
        endpoints = {"node1": "https://127.0.0.1:12345", "node2": "https://127.0.0.1:12346"}
        errors = [self.smoke_http_error(endpoints["node2"], 503),
                  self.smoke_http_error(endpoints["node2"], 404),
                  self.smoke_http_error(endpoints["node2"], 404)]
        with patch.object(example, "ready", side_effect=[("node1", endpoints)] + [("node2", endpoints)] * 2), \
             patch.object(example, "request", side_effect=[b"manifest", errors[0], b"manifest", errors[1], errors[2]]) as request, \
             patch.object(demo.time, "sleep"):
            self.assertEqual(example.finish_smoke_object("unique", "node1", endpoints, False),
                             ("node2", endpoints))
            self.assertEqual(sum(call.args[2:] == ("DELETE",) for call in request.call_args_list), 1)

    def test_final_get_503_rechecks_quorum_without_repeating_delete(self):
        example = demo.Demo(Path("/tmp/kagi-demo-test"), 10)
        endpoints = {"node1": "https://127.0.0.1:12345", "node2": "https://127.0.0.1:12346"}
        read_error = self.smoke_http_error(endpoints["node1"], 503, b"metadata read quorum unavailable")
        missing = self.smoke_http_error(endpoints["node2"], 404)
        with patch.object(example, "ready", side_effect=[("node1", endpoints), ("node2", endpoints)]) as ready, \
             patch.object(example, "request", side_effect=[b"manifest", b"", read_error, missing]) as request:
            self.assertEqual(example.finish_smoke_object("unique", "node1", endpoints, False),
                             ("node2", endpoints))
            self.assertEqual(ready.call_count, 2)
            self.assertEqual(request.call_args_list[1].args,
                             (endpoints["node2"], "/v1/object/unique", "DELETE"))
            self.assertEqual(request.call_args_list[2].args,
                             (endpoints["node1"], "/v1/object/unique"))
            self.assertEqual(request.call_args_list[3].args,
                             (endpoints["node2"], "/v1/object/unique"))

    def test_final_delete_never_succeeds_if_metadata_already_missing(self):
        example = demo.Demo(Path("/tmp/kagi-demo-test"), 10)
        endpoints = {"node1": "https://127.0.0.1:12345", "node2": "https://127.0.0.1:12346"}
        with patch.object(example, "ready", return_value=("node1", endpoints)), \
             patch.object(example, "request", side_effect=self.smoke_http_error(endpoints["node1"], 404)) as request:
            with self.assertRaisesRegex(RuntimeError, "metadata disappeared before its DELETE"):
                example.finish_smoke_object("unique", "node1", endpoints, False)
            request.assert_called_once()

    def test_s3_bucket_retry_deadline(self):
        example = demo.Demo(Path("/tmp/kagi-demo-test"), 10)
        endpoint = "https://127.0.0.1:12345"
        endpoints = {"node1": endpoint}
        with patch.object(example, "endpoints", return_value=endpoints), \
             patch.object(example, "ready") as ready, \
             patch.object(example, "s3_request", return_value=(503, b"")) as signed, \
             patch.object(demo.time, "monotonic", side_effect=[0, 0, 11]):
            with self.assertRaisesRegex(RuntimeError, "timed out after HTTP 503"):
                example.s3_create_bucket("node1", endpoints)
            signed.assert_called_once()
            ready.assert_not_called()

    def test_ready_requires_stable_metadata_budget(self):
        example = demo.Demo(Path("/tmp/kagi-demo-test"), 10,
                            topology=ROOT / "deploy/demo/topology.json")
        nodes = sorted(h["id"] for h in example.hosts.values())
        endpoints = {node: f"https://127.0.0.1:{12340+i}" for i, node in enumerate(nodes)}
        def status(url, path, timeout):
            node = next(n for n, endpoint in endpoints.items() if endpoint == url)
            return json.dumps({"node_id": node, "role": "leader" if node == nodes[0] else "follower",
                               "leader": nodes[0], "term": 4, "quorum": len(nodes)//2+1,
                               "commit_index": 2, "joint": False, "voters": nodes,
                               "protection": {"metadata_budget_validated": True}}).encode()
        with patch.object(example, "endpoints", return_value=endpoints), \
             patch.object(example, "request", side_effect=status) as requests, \
             patch.object(demo.time, "sleep"):
            self.assertEqual(example.ready(), (nodes[0], endpoints))
            self.assertEqual(requests.call_count, 2 * len(nodes))
        def unsafe(url, path, timeout):
            value = json.loads(status(url, path, timeout))
            value["protection"]["metadata_budget_validated"] = False
            return json.dumps(value).encode()
        with patch.object(example, "endpoints", return_value=endpoints), \
             patch.object(example, "request", side_effect=unsafe), patch.object(demo.time, "sleep"):
            with self.assertRaisesRegex(RuntimeError, "modeled metadata failure budget"):
                example.ready()


    def test_degraded_smoke_commits_without_full_placement(self):
        with tempfile.TemporaryDirectory() as temporary:
            state = Path(temporary)
            example = demo.Demo(state, 10)
            native = "https://127.0.0.1:12345"
            s3 = "https://127.0.0.1:12346"
            demo.write_json(state / "welcome-object.json", {"key": "welcome-demo-" + "a" * 32})
            with patch.object(example, "ready", return_value=("node1", {"node1": native})) as ready, \
                 patch.object(example, "check_console_admin") as admin, \
                 patch.object(example, "request", side_effect=[
                     b"Kagi disposable demonstration\n" * 256, b'{"commit_index": 4}', b'{"commit_index": 5, "last_applied": 5}'
                 ]) as request, patch.object(example, "endpoints", return_value={"node1": s3}), \
                 patch.object(example, "s3_request", side_effect=[(204, b""), (404, b"")]) as signed:
                example.degraded_smoke()
                ready.assert_called_once_with(require_all=False)
                admin.assert_called_once_with({"node1": native})
                self.assertEqual(request.call_args_list[0].args[1], "/v1/object/welcome-demo-" + "a" * 32)
                self.assertEqual(signed.call_args_list[0].args[2], "DELETE")
                self.assertTrue(signed.call_args_list[0].args[1].startswith("/kagi-demo/degraded-probe-"))

    def test_cleanup_only_unique_project(self):
        with tempfile.TemporaryDirectory() as temporary:
            state = Path(temporary) / "demo"
            state.mkdir()
            project = "kagi-demo-0123456789abcdef"
            demo.write_json(state / demo.MARKER, {"version": 1, "project": project})
            with patch.object(demo, "output", side_effect=["", "image-id"]) as output:
                with patch.object(demo, "command") as cmd:
                    demo.Demo(state, 10).down()
                    self.assertIn(project, cmd.call_args_list[0].args)
                    self.assertIn("down", cmd.call_args_list[0].args)
                    self.assertEqual(cmd.call_args_list[1].args, ("docker", "image", "rm", project))
                    self.assertIn(f"label={demo.LABEL}={project}", output.call_args_list[0].args)
            self.assertFalse(state.exists())


if __name__ == "__main__":
    unittest.main()
