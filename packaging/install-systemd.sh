#!/bin/sh
set -eu

if [ "$(id -u)" -ne 0 ]; then
  echo "Run this installer with sudo." >&2
  exit 1
fi

BINARY="${1:-./edge-compute}"
if [ ! -f "$BINARY" ]; then
  echo "Binary not found: $BINARY" >&2
  exit 1
fi
if [ ! -f packaging/edge-compute.service ]; then
  echo "Run this script from the repository root." >&2
  exit 1
fi

if ! getent group edge-compute >/dev/null 2>&1; then
  groupadd --system edge-compute
fi
if ! getent passwd edge-compute >/dev/null 2>&1; then
  useradd --system --gid edge-compute --home-dir /var/lib/edge-compute --no-create-home --shell /usr/sbin/nologin edge-compute
fi

install -D -o root -g root -m 0755 "$BINARY" /usr/local/bin/edge-compute
install -D -o root -g root -m 0644 packaging/edge-compute.service /etc/systemd/system/edge-compute.service
install -d -o root -g edge-compute -m 0750 /etc/edge-compute

if [ ! -f /etc/edge-compute/worker.env ]; then
  cat > /etc/edge-compute/worker.env <<'EOF'
EDGE_COMPUTE_CONTROLLER=https://controller.example.com
EDGE_COMPUTE_TOKEN=replace-with-your-controller-token
EOF
fi
chown root:edge-compute /etc/edge-compute/worker.env
chmod 0640 /etc/edge-compute/worker.env

systemctl daemon-reload
echo "Installed edge-compute."
echo "Edit /etc/edge-compute/worker.env, then run:"
echo "  sudo systemctl enable --now edge-compute"
