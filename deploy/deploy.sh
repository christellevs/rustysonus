#!/bin/sh
# Builds the meeting server and installs or updates it over SSH.
# Usage: deploy/deploy.sh HOST
set -e
HOST=${1:?usage: deploy.sh HOST}
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
T=x86_64-unknown-linux-musl
RUSTFLAGS="-C linker=rust-lld -C strip=symbols" cargo build --release --no-default-features --bin rustysonus-server --target $T
scp -q target/$T/release/rustysonus-server "$HOST:/usr/local/bin/rustysonus-server.new"
scp -q deploy/rustysonus-server.service "$HOST:/etc/systemd/system/rustysonus-server.service"
ssh "$HOST" 'chmod 755 /usr/local/bin/rustysonus-server.new && mv /usr/local/bin/rustysonus-server.new /usr/local/bin/rustysonus-server &&
  systemctl daemon-reload && systemctl enable -q rustysonus-server && systemctl restart rustysonus-server && sleep 1 && systemctl is-active rustysonus-server'
