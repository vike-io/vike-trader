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
#   0. puts `AllowStreamLocalForwarding local` first in /etc/ssh/sshd_config, validated, and reloads ssh: the one line
#      it writes in /etc, so a guest's ssh tunnel can make no Unix socket on this server (`sshd_stream_local`), and
#      its proof into the app folder, for vikectl where only root reads sshd_config (`stream_local_proof`);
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
# Run again on a server it installed, it skips steps 1 and 2 and downloads the image `VIKE_VERSION` names (step 3).
# When that is the image the server runs, it changes nothing: it starts the server if it is stopped and prints the
# line. When it is another (a newer release, or an older one named), it moves the server to it (`move_to_image`):
# `vikectl down`, the stopped container removed, step 4's copy of the image's `vikectl` and `vike-trader` into bin/,
# then `vikectl up`, which makes the container from the new image and lays that image's payload first. The project's
# data is never touched: settings/ (the key store included), the journals and the datahub stay as they are. To go
# back, run it again with the version it names.
set -euo pipefail

# The image version: `latest`, the newest published image (release-image.yml gives it that tag only after its smokes
# pass). `VIKE_VERSION=<version> bash …` picks one; the last line names the version that was installed.
VIKE_VERSION="${VIKE_VERSION:-latest}"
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

# `vikectl up`, which waits until every daemon it saw starting says it is ready. `$1`: the version a failed move left.
start_server() {
  as_app "$PROJECT/bin/vikectl" --project "$PROJECT" up ||
    die "the server did not start: 'vikectl up' above says why${1:+ (to go back to $1: run this script again with VIKE_VERSION=$1)}"
}

# The version of bin/vike-trader, from the binary itself (`latest` names none); nothing when it says none.
installed_version() {
  "$PROJECT/bin/vike-trader" --version 2> /dev/null | awk 'NR == 1 { print $2 }' || true
}

# A value bin/vikectl holds (`IMAGE`, `NAME`), read from it rather than spelled a second time here.
vikectl_says() {
  sed -n "s/^readonly $1=//p" "$PROJECT/bin/vikectl"
}

# 3. The image: `ref`, the first registry that serves `VIKE_VERSION`.
pull_image() {
  local candidate
  for candidate in "${IMAGE_REFS[@]}"; do
    say "downloading $candidate"
    if docker pull -q "$candidate" > /dev/null; then
      ref="$candidate"
      return 0
    fi
  done
  die "could not download vike-trader $VIKE_VERSION from either registry (docker's reason is above; \
the published versions: hub.docker.com/r/vikeio/vike-trader/tags)"
}

# Step 4's tools: the image's own `vikectl` and `vike-trader` into bin/ (the desktop's "Connect over ssh" runs
# bin/vike-trader there), each copied beside and renamed over the old one (a vike-trader a connected desktop runs
# cannot be written in place), then the image tagged as the one vikectl runs, `<IMAGE>:current`.
take_image() {
  local cid f local_image
  cid="$(docker create "$ref")"
  docker cp -L "$cid:/opt/vike/vikectl" "$PROJECT/bin/vikectl.new"
  docker cp -L "$cid:/opt/vike/bin/vike-trader" "$PROJECT/bin/vike-trader.new"
  docker rm "$cid" > /dev/null
  for f in vikectl vike-trader; do
    chown "$APP_USER:$APP_USER" "$PROJECT/bin/$f.new"
    chmod 755 "$PROJECT/bin/$f.new"
    mv -f "$PROJECT/bin/$f.new" "$PROJECT/bin/$f"
  done
  local_image="$(vikectl_says IMAGE)"
  [ -n "$local_image" ] || die "the image's vikectl names no IMAGE: this script and that image disagree"
  docker tag "$ref" "$local_image:current"
}

# A re-run's step 4: the server moves to the image `ref` names, unless it runs that image already (then it is only
# started if stopped). The container's name and image are read from the INSTALLED vikectl, the one that made it. The
# old vikectl stops the server; the stopped container is removed (never forced), because `up` starts an existing
# container on the image it was made from; `take_image`; then the new vikectl's `up` makes the container from the new
# image, laying its payload first. Nothing else in the project is written here.
move_to_image() {
  local name image runs was
  name="$(vikectl_says NAME)"
  image="$(vikectl_says IMAGE)"
  [ -n "$name" ] && [ -n "$image" ] || die "the installed vikectl names no NAME or IMAGE: this script and it disagree"
  runs="$( { docker container inspect -f '{{.Image}}' "$name" 2> /dev/null; } || docker image inspect -f '{{.Id}}' "$image:current" 2> /dev/null || true)"
  if [ "$runs" = "$(docker image inspect -f '{{.Id}}' "$ref")" ]; then
    say "already installed in $PROJECT, on $ref: nothing to move. Starting it if it is stopped."
    start_server
    return 0
  fi
  was="$(installed_version)"
  say "moving $PROJECT from vike-trader ${was:-?} to $ref (settings, the key store, journals and data stay as they are)"
  as_app "$PROJECT/bin/vikectl" --project "$PROJECT" down ||
    die "the server did not stop ('vikectl down' above says why): it was not moved, and bin/ is as it was"
  if docker container inspect "$name" > /dev/null 2>&1; then docker rm "$name" > /dev/null; fi
  take_image
  start_server "$was"
  say "vike-trader $(installed_version) is running ($ref)"
}

# The ONE line a root install writes in /etc (decision 0260's exception, the owner's ruling of 2026-11-17): a guest's
# tunnel-only ssh line refuses every TCP `-R`, but only sshd refuses a Unix-socket `-R`, by `AllowStreamLocalForwarding
# local` (decision 0288). sshd keeps the FIRST value it reads, Ubuntu's file opens with an Include of sshd_config.d,
# and a line after a `Match` belongs to that block, so the line goes FIRST. A copy is validated (`sshd -t`) and its
# effective value read (`sshd -T`) before it replaces `$1`, so no broken sshd_config is ever left; then ssh reloads (a
# socket-activated ssh.service that is not running reads the file when it starts). Already first and effective:
# nothing changes. Returns 0 when the line is effective (then the caller writes `stream_local_proof`), else 1, which
# never fails the install. Held equal, byte for byte, in deploy/docker/server-install.sh and deploy/docker/vikectl.
sshd_stream_local() {
  local conf="$1" line='AllowStreamLocalForwarding local' sshd new
  sshd="$(command -v sshd || echo /usr/sbin/sshd)"
  [ -x "$sshd" ] && [ -f "$conf" ] && [ ! -L "$conf" ] || { say "!! no sshd, or no plain $conf: '$line' is not set"; return 1; }
  # As root both test modes refuse without sshd's privilege separation folder, which Ubuntu 24.04's socket-activated
  # ssh.service makes only when it starts (measured: "Missing privilege separation directory: /run/sshd").
  [ -d /run/sshd ] || mkdir -m 0755 /run/sshd || true
  if [ "$(awk '!/^[[:space:]]*(#|$)/ { print; exit }' "$conf")" = "$line" ] &&
    [ "$("$sshd" -T -f "$conf" 2> /dev/null | awk '$1 == "allowstreamlocalforwarding" { print $2 }')" = local ]; then
    return 0
  fi
  new="$(mktemp "$conf.XXXXXX")" || { say "!! could not write beside $conf: '$line' is not set"; return 1; }
  { printf '%s\n' "$line" && cat "$conf"; } > "$new" && chmod --reference="$conf" "$new" && chown --reference="$conf" "$new" &&
    "$sshd" -t -f "$new" &&
    [ "$("$sshd" -T -f "$new" 2> /dev/null | awk '$1 == "allowstreamlocalforwarding" { print $2 }')" = local ] &&
    mv -f "$new" "$conf" || {
    rm -f "$new"
    say "!! '$line' could not be made effective (sshd's reason, if any, is above): $conf is unchanged, and vikectl refuses to invite a guest until it is"
    return 1
  }
  say "sshd: '$line' is the first line of $conf now (a guest's tunnel can make no Unix socket here)"
  systemctl try-reload-or-restart ssh.service 2> /dev/null || systemctl try-reload-or-restart sshd.service 2> /dev/null ||
    say "!! could not reload ssh: until 'systemctl reload ssh' the running sshd still allows a Unix-socket -R"
  return 0
}

# What `access_stream_local` reads where the app user cannot read sshd_config at all (a provider's CIS hardening
# leaves it 0600 root: Vultr's Ubuntu 24.04): `<project $1>/var/sshd-stream-local`, written by a root install right
# after `sshd_stream_local` found the line effective, owned like the project folder. It is trusted only while it is
# not older than sshd_config, so an edit of that file since makes it stale. It never fails the install. Held equal,
# byte for byte, in deploy/docker/server-install.sh and deploy/docker/vikectl.
stream_local_proof() {
  local var="$1/var"
  { [ -d "$var" ] || { mkdir "$var" && chown --reference="$1" "$var"; }; } &&
    printf 'AllowStreamLocalForwarding local is effective in /etc/ssh/sshd_config (sshd -T as root, %s)\n' "$(date -u +%FT%TZ)" > "$var/sshd-stream-local" &&
    chown --reference="$1" "$var/sshd-stream-local" ||
    say "!! could not write $var/sshd-stream-local: where only root reads sshd_config, vikectl invites no guest"
  return 0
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

# 0. Before the re-run's exit, so a server installed before this step gets the line too. Its proof goes into the
# project folder once that exists (`stream_local_proof`).
stream_local=no
sshd_stream_local /etc/ssh/sshd_config && stream_local=yes

if [ -x "$PROJECT/bin/vikectl" ]; then
  [ "$stream_local" = no ] || stream_local_proof "$PROJECT"
  pull_image
  move_to_image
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
pull_image

# 4. The app folder, the image's own tools in its bin/ (vikectl runs the image it names `<IMAGE>:current`, as a deploy
# tags its build), then the server install.
install -d -o "$APP_USER" -g "$APP_USER" "$PROJECT" "$PROJECT/bin" "$PROJECT/settings"
[ "$stream_local" = no ] || stream_local_proof "$PROJECT"
take_image

say "installing the server in $PROJECT as $APP_USER"
as_app "$PROJECT/bin/vikectl" --project "$PROJECT" install
start_server
installed="$(installed_version)"
say "vike-trader ${installed:-$VIKE_VERSION} is running ($ref)"
say_address
