#!/bin/sh
# SPDX-License-Identifier: CC-BY-NC-SA-4.0
# Runs once in a network-disabled container, as the invoking user's UID/GID.
set -eu
umask 077
cd /demo
[ "$#" -ge 6 ] || { echo 'at least six demo nodes required' >&2; exit 2; }
for node in "$@"; do
    case "$node" in
        node[1-9]|node1[0-2]) ;;
        *) echo "invalid demo node alias: $node" >&2; exit 2 ;;
    esac
done
openssl rand -out join.raw 32
openssl base64 -A -in join.raw -out join.b64
b3sum --no-names join.raw > join.hash
rm join.raw
openssl rand -base64 32 > metadata.b64
openssl rand -hex 24 > password
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes \
    -keyout ca.key -out ca.pem -days 30 -subj '/CN=Kagi disposable demo CA' \
    -addext 'basicConstraints=critical,CA:TRUE' \
    -addext 'keyUsage=critical,keyCertSign,cRLSign' >/dev/null 2>&1
for n in "$@"; do
    mkdir -p "$n/pki" "$n/data"
    kagi-cluster-host generate-pq-identity --public "$n/pki/identity.pub" \
        --secret "$n/pki/identity.key"
    openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes \
        -keyout "$n/pki/tls.key" -out "$n/pki/tls.csr" -subj "/CN=$n" >/dev/null 2>&1
    printf 'subjectAltName=DNS:%s,DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth,clientAuth\nkeyUsage=digitalSignature\n' "$n" > "$n/pki/tls.ext"
    openssl x509 -req -in "$n/pki/tls.csr" -CA ca.pem -CAkey ca.key \
        -CAcreateserial -out "$n/pki/tls.pem" -days 30 \
        -extfile "$n/pki/tls.ext" >/dev/null 2>&1
    rm "$n/pki/tls.csr" "$n/pki/tls.ext"
    cp ca.pem "$n/pki/ca.pem"
done
rm ca.key ca.srl
for n in "$@"; do
    for peer in "$@"; do
        if [ "$peer" != "$n" ]; then
            cp "$peer/pki/identity.pub" "$n/pki/$peer.pub"
        fi
    done
    cp password "$n/password"
done
