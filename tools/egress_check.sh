#!/usr/bin/env bash
# Egress gate: the only networked code may be the single HTTP transport in the
# CLI. Anything that opens a socket elsewhere fails the build.
#
# This is a static check, not packet capture: it proves where network APIs are
# referenced, not what a running binary sends.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

allowed="crates/cli/src/main.rs"
pattern='\b(ureq|reqwest|TcpStream|UdpSocket|TcpListener|std::net)\b'
hits=$(grep -rlnE "$pattern" crates --include='*.rs' | grep -vx "$allowed" || true)

if [ -n "$hits" ]; then
    echo "network code outside $allowed:" >&2
    echo "$hits" >&2
    exit 1
fi
echo "egress check ok: only $allowed opens connections"
