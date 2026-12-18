#!/usr/bin/env bash
# TLS を必須にした PostgreSQL を Docker で起動し、domaid の TLS 接続を確かめる。
#   使い方: bash .github/scripts/postgres-tls.sh target/debug/domaid
# 確かめること:
#   - 正しい認証局（DOMAID_DATABASE_CA_FILE）なら接続できる。チャネルバインディングを必須にしても接続できる
#   - 認証局を指定しない（OS の認証局）・別の認証局を指定すると、証明書の検証で止まる
#   - TLS を使わない接続（sslmode=disable）は、サーバーが拒否する
# 証明書・鍵・パスワードは、この場で作って捨てる。
set -euo pipefail
binary=$(realpath "$1")
work=$(mktemp -d)
cleanup() {
  docker rm -f domaid-pg-tls >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT
cd "$work"

openssl req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.pem -days 1 -subj "/CN=domaid-test-ca" 2>/dev/null
openssl req -newkey rsa:2048 -nodes -keyout server.key -out server.csr -subj "/CN=localhost" 2>/dev/null
printf "subjectAltName=DNS:localhost\n" > ext.cnf
openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial -out server.pem -days 1 -extfile ext.cnf 2>/dev/null
openssl req -x509 -newkey rsa:2048 -nodes -keyout other.key -out other-ca.pem -days 1 -subj "/CN=other-ca" 2>/dev/null
# TCP の接続は TLS だけを受け付ける。
printf 'local all all trust\nhostssl all all all scram-sha-256\n' > pg_hba.conf
chmod 644 ./*.pem ./*.key pg_hba.conf
password=$(openssl rand -hex 16)

# サーバーの鍵は postgres 利用者だけが読める必要があるので、コンテナの中で写して権限を変える。
docker run -d --name domaid-pg-tls -p 127.0.0.1:5544:5432 \
  -e POSTGRES_PASSWORD="$password" -e POSTGRES_DB=domaid_tls \
  -v "$work:/certs:ro" --entrypoint bash postgres:16 -c '
    cp /certs/server.pem /certs/server.key /certs/pg_hba.conf /tmp/
    chown postgres /tmp/server.pem /tmp/server.key /tmp/pg_hba.conf
    chmod 600 /tmp/server.key
    exec docker-entrypoint.sh postgres -c ssl=on -c ssl_cert_file=/tmp/server.pem \
      -c ssl_key_file=/tmp/server.key -c hba_file=/tmp/pg_hba.conf' >/dev/null
ready=false
for _ in $(seq 1 60); do
  if docker exec domaid-pg-tls pg_isready -U postgres -h 127.0.0.1 >/dev/null 2>&1; then
    ready=true
    break
  fi
  sleep 1
done
[[ "$ready" = true ]] || { docker logs domaid-pg-tls; exit 1; }

url="postgresql://postgres:${password}@localhost:5544/domaid_tls"
case_number=0
# 期待（ok または止まるときの文言）、URL、認証局のファイル（空なら指定しない）
check() {
  local expected=$1 target=$2 ca=$3 output status
  case_number=$((case_number + 1))
  set +e
  output=$(env -u DOMAID_DATABASE_CA_FILE DOMAID_DATABASE_URL="$target" ${ca:+DOMAID_DATABASE_CA_FILE="$ca"} \
    "$binary" case init "$work/case-$case_number" 2>&1)
  status=$?
  set -e
  if [[ "$expected" = ok ]]; then
    [[ $status -eq 0 ]] || { echo "接続できるはずが失敗した: ${target%%\?*}?… $output"; exit 1; }
  else
    [[ $status -ne 0 && "$output" == *"$expected"* ]] || {
      echo "「$expected」で止まるはずが違った: $output"
      exit 1
    }
  fi
  echo "ok: $expected (${target##*\?})"
}
check ok "$url?sslmode=require" "$work/ca.pem"
check ok "$url?sslmode=require&channel_binding=require" "$work/ca.pem"
check UnknownIssuer "$url?sslmode=require" ""
check UnknownIssuer "$url?sslmode=require" "$work/other-ca.pem"
check "no encryption" "$url?sslmode=disable" "$work/ca.pem"
