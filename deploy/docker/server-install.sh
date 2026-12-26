#!/bin/bash
# server-install.sh — a vike-trader server on a stock Ubuntu 24.04 (x86-64), in one script: the server install
# (decision 0260, `deploy/docker/vikectl`'s container mode) from the PUBLISHED image, with nothing to type.
#
# Two ways to run it, the same file:
#   * as the server's user data when you create it (the "cloud config", "user data" or "startup script" field of
#     the provider's form): cloud-init runs it once, as root, at the first boot, and logs it to
#     /var/log/cloud-init-output.log;
#   * on an Ubuntu server you already reach over SSH:  curl -fsSL <this file's raw URL> | sudo bash
#
# What it does, in order:
#   1. installs Docker from Ubuntu's own archive (`docker.io`), unless a docker is already there;
#   2. creates the app user `viketrader` (no password, no sudo, in the `docker` group) and lets the SSH keys this server
#      was created with, and the one in `VIKE_SSH_KEY` if set, log in as it: the desktop connects as that user;
#   3. downloads the image `vikeio/vike-trader:<VIKE_VERSION>` from Docker Hub, or the same image from GHCR when
#      Docker Hub does not answer;
#   4. in the app folder (/srv/viketrader), as `viketrader`: copies the image's own `vikectl` and `vike-trader` into its
#      bin/ (the desktop's "Connect over ssh" runs bin/vike-trader there), then `vikectl install` and `vikectl up`.
#      Every daemon starts; every account is PAPER until you add one.
#
# ⚠ It opens NO port and touches no firewall: every daemon listens on loopback only, and the desktop reaches them
# through SSH (Data Manager > Backend > Server > "Connect over ssh", with the line printed at the end). It asks for no
# credential and prints none.
#
# Run again on a server it installed, it installs nothing: it starts the server if it is stopped and prints the line.
# shortcut: no upgrade here (a re-run with a newer VIKE_VERSION keeps the running image); add one when a published
# image has a second version worth moving to.
set -euo pipefail

# The image version: the newest one PROVEN by this script on a fresh server. `VIKE_VERSION=0.1.108 bash …` picks
# another.
VIKE_VERSION="${VIKE_VERSION:-0.1.107}"
readonly APP_USER=viketrader
# Never `/srv/vike-<anything>`: scripts/publish_mirror.sh's REDACT rewrites every such path to `/srv/vike-<unit>`,
# which in the PUBLIC copy of this file is a bash syntax error.
readonly PROJECT=/srv/viketrader
readonly IMAGE_REFS=("docker.io/vikeio/vike-trader:$VIKE_VERSION" "ghcr.io/vike-io/vike-trader:$VIKE_VERSION")

say() { printf 'vike-trader install: %s\n' "$*"; }
die() {
  printf 'vike-trader install: %s\n' "$*" >&2
  exit 1
}

# Run as the app user, in a clean environment (cloud-init's root environment is not the user's).
as_app() {
  runuser -u "$APP_USER" -- env -i -C "$PROJECT" HOME="/home/$APP_USER" USER="$APP_USER" LOGNAME="$APP_USER" \
    PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin "$@"
}

# The line the desktop's "Connect over ssh" takes. The address is this server's own; behind a provider's NAT (AWS)
# it is the private one, so the provider's PUBLIC address goes in its place.
say_address() {
  local ip
  ip="$(ip -4 route get 1.1.1.1 2> /dev/null | awk '{ for (i = 1; i < NF; i++) if ($i == "src") { print $(i + 1); exit } }')"
  say "connect the desktop (Data Manager > Backend > Server > Connect over ssh) to:  $APP_USER@${ip:-<this server>}:$PROJECT"
  say "(use the public IP address your provider shows if it differs from ${ip:-the one above})"
}

# `vikectl up`, which waits until every daemon it saw starting says it is ready.
start_server() {
  as_app "$PROJECT/bin/vikectl" --project "$PROJECT" up && return 0
  # shortcut: the vikectl of images up to 0.1.107 also waits for a daemon that exits 0 by design (the telegram
  # channel, which has no bot on a fresh install) and so calls every first start unhealthy; drop this once
  # VIKE_VERSION names an image whose vikectl skips a `done` daemon.
  as_app "$PROJECT/bin/vikectl" --project "$PROJECT" status || true
  [ -n "$(docker ps -q --filter name='^vike$' --filter status=running)" ] \
    || die "the server did not start: 'vikectl status' above says why"
  say "the server runs; 'telegram done' above is expected (no bot set up yet), and a 'parked' daemon names its cure"
}

[ "$(id -u)" = 0 ] || die "run it as root: sudo bash $0"
# shellcheck source=/dev/null
. /etc/os-release
[ "${ID:-}" = ubuntu ] || die "this script installs on Ubuntu; this server runs '${ID:-unknown}'"
case "${VERSION_ID:-0}" in
  24.* | 2[5-9].* | [3-9]?.*) ;;
  *) die "Ubuntu ${VERSION_ID:-?} is too old: the bin/vike-trader this installs needs Ubuntu 24.04 or newer" ;;
esac
[ "$(uname -m)" = x86_64 ] || die "the image is built for x86-64; this server is $(uname -m)"

if [ -x "$PROJECT/bin/vikectl" ]; then
  say "already installed in $PROJECT; this script does not upgrade. Starting it if it is stopped."
  start_server
  say_address
  exit 0
fi

# 1. Docker. At first boot unattended-upgrades may hold the apt lock for minutes: wait for it rather than fail.
if ! command -v docker > /dev/null; then
  say "installing Docker (Ubuntu's docker.io)"
  apt-get -o DPkg::Lock::Timeout=900 -q update
  DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=900 -q -y install docker.io
fi
systemctl enable --now docker > /dev/null
docker info > /dev/null || die "docker is installed but its daemon does not answer (systemctl status docker)"

# 2. The app user, and the SSH keys this server was created with (root's, and the provider's default user's).
id "$APP_USER" > /dev/null 2>&1 || useradd --create-home --shell /bin/bash "$APP_USER"
usermod -aG docker "$APP_USER"
keys="/home/$APP_USER/.ssh/authorized_keys"
install -d -m 700 -o "$APP_USER" -g "$APP_USER" "/home/$APP_USER/.ssh"
touch "$keys"
# Only the key itself is copied, never a line's options: where root login is off (AWS, Azure, OVHcloud images),
# cloud-init writes root's keys behind `command="echo 'Please login as the user …';exit 142"`, and sshd takes the
# FIRST line that matches a key, so a verbatim copy shuts the app user out with that message.
for src in /root/.ssh/authorized_keys /home/*/.ssh/authorized_keys; do
  [ -f "$src" ] && [ "$src" != "$keys" ] || continue
  while IFS= read -r line; do
    case "$line" in '#'*) continue ;; esac
    [[ $line =~ (^|[[:space:]])((sk-)?(ssh|ecdsa)-[A-Za-z0-9@.-]+[[:space:]]+[A-Za-z0-9+/=]{20,}) ]] || continue
    key="${BASH_REMATCH[2]}"
    grep -qF -- "$key" "$keys" || printf '%s\n' "$key" >> "$keys"
  done < "$src"
done
# A key handed in by the caller, for a provider whose server holds no key of its own when the user data runs (Google
# Cloud: the README's `VIKE_SSH_KEY=… bash`).
if [ -n "${VIKE_SSH_KEY:-}" ]; then
  grep -qxF -- "$VIKE_SSH_KEY" "$keys" || printf '%s\n' "$VIKE_SSH_KEY" >> "$keys"
fi
chown "$APP_USER:$APP_USER" "$keys"
chmod 600 "$keys"
[ -s "$keys" ] || say "⚠ no SSH key found for this server: add yours to $keys to connect the desktop"

# 3. The image.
ref=""
for candidate in "${IMAGE_REFS[@]}"; do
  say "downloading $candidate"
  if docker pull -q "$candidate" > /dev/null; then
    ref="$candidate"
    break
  fi
done
[ -n "$ref" ] || die "could not download vike-trader $VIKE_VERSION from either registry (docker's reason is above; \
the published versions: hub.docker.com/r/vikeio/vike-trader/tags)"

# 4. The app folder, the image's own tools in its bin/, then the server install.
install -d -o "$APP_USER" -g "$APP_USER" "$PROJECT" "$PROJECT/bin" "$PROJECT/settings"
cid="$(docker create "$ref")"
docker cp -L "$cid:/opt/vike/vikectl" "$PROJECT/bin/vikectl"
docker cp -L "$cid:/opt/vike/bin/vike-trader" "$PROJECT/bin/vike-trader"
docker rm "$cid" > /dev/null
chown "$APP_USER:$APP_USER" "$PROJECT/bin/vikectl" "$PROJECT/bin/vike-trader"
chmod 755 "$PROJECT/bin/vikectl" "$PROJECT/bin/vike-trader"

# vikectl runs the image it names `<IMAGE>:current` (a deploy tags its build so): read the name from the vikectl this
# image carries rather than spell it a second time here.
local_image="$(sed -n 's/^readonly IMAGE=//p' "$PROJECT/bin/vikectl")"
[ -n "$local_image" ] || die "the image's vikectl names no IMAGE: this script and that image disagree"
docker tag "$ref" "$local_image:current"

say "installing the server in $PROJECT as $APP_USER"
as_app "$PROJECT/bin/vikectl" --project "$PROJECT" install
start_server
# shortcut: the entrypoint of images up to 0.1.107 creates the settings without the datahub's address for a client,
# so the desktop connects and sees no data; write it (the value `deploy/docker/entrypoint.sh` writes, with its why)
# and restart the tradehub, which reads it at start. Drop this once VIKE_VERSION names an image whose entrypoint
# writes it.
advertise="$(as_app "$PROJECT/bin/vike-trader" config show | awk '$1 == "config.datahub_advertise_addr" { print $3 }')" ||
  die "'vike-trader config show' failed in $PROJECT"
if [ "$advertise" = default ]; then
  as_app "$PROJECT/bin/vike-trader" config set config.datahub_advertise_addr 127.0.0.1:7878 > /dev/null
  as_app "$PROJECT/bin/vikectl" --project "$PROJECT" restart tradehub
fi
say "vike-trader $VIKE_VERSION is running ($ref)"
say_address
