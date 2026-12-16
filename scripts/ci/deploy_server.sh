#!/bin/sh
# =============================================================================
# 从 CNB 流水线 SSH 到腾讯云部署 Farwing Server。
#
# 密钥仓库 imports（ChenXu233/secrets 的 farwing-deploy.yml）提供：
#   DEPLOY_HOST / DEPLOY_SSH_KEY / [DEPLOY_SSH_PORT] / [DEPLOY_SSH_USER]
#   / [DEPLOY_KNOWN_HOSTS] / [DEPLOY_DOCKER_CONFIG]
# 触发变量：CNB_BRANCH（v* tag_push 下即 tag 名），即要部署的镜像 tag。
#
# 部署逻辑不放在服务器上：每次流水线把 compose.yaml 和 remote-deploy.sh
# scp 到 /opt/farwing，再在服务器上执行。
# =============================================================================
set -eu

log() { printf '==> %s\n' "$*"; }
die() { printf '!! %s\n' "$*" >&2; exit 1; }

cd "$(dirname "$0")/../.."

[ -n "${DEPLOY_HOST:-}" ] || die "DEPLOY_HOST 未配置 —— 见密钥仓库 farwing-deploy.yml"
[ -n "${DEPLOY_SSH_KEY:-}" ] || die "DEPLOY_SSH_KEY 未配置 —— 见密钥仓库 farwing-deploy.yml"

TAG="${FARWING_TAG:-${CNB_BRANCH:-}}"
case "$TAG" in
  v[0-9]*) ;;
  *) die "部署只接受发布 tag（当前: '${TAG:-未设置}'）" ;;
esac
case "$TAG" in
  *[!0-9A-Za-z._-]*) die "非法的发布 tag: $TAG" ;;
esac

IMAGE_REPO="${FARWING_IMAGE_REPO:-docker.cnb.cool/chenxu233/farwing/farwing-server}"
SSH_PORT="${DEPLOY_SSH_PORT:-22}"
SSH_USER="${DEPLOY_SSH_USER:-ubuntu}"
REMOTE_DIR="${FARWING_REMOTE_DIR:-/opt/farwing}"
DOCKER_CONFIG_DIR="${DEPLOY_DOCKER_CONFIG:-/home/ubuntu/.docker}"
TARGET="$SSH_USER@$DEPLOY_HOST"

log "准备 SSH 凭据"
mkdir -p "$HOME/.ssh"
chmod 700 "$HOME/.ssh"
KEY_FILE="$HOME/.ssh/farwing_deploy_key"
KH_FILE="$HOME/.ssh/farwing_known_hosts"
printf '%s\n' "$DEPLOY_SSH_KEY" | tr -d '\r' > "$KEY_FILE"
chmod 600 "$KEY_FILE"
if [ -n "${DEPLOY_KNOWN_HOSTS:-}" ]; then
  printf '%s\n' "$DEPLOY_KNOWN_HOSTS" | tr -d '\r' > "$KH_FILE"
  STRICT="-o StrictHostKeyChecking=yes"
else
  : > "$KH_FILE"
  ssh-keyscan -p "$SSH_PORT" -T 10 "$DEPLOY_HOST" 2>/dev/null >> "$KH_FILE" || true
  STRICT="-o StrictHostKeyChecking=accept-new"
fi

SSH_OPTS="-i $KEY_FILE -p $SSH_PORT -o UserKnownHostsFile=$KH_FILE -o ConnectTimeout=15 -o ServerAliveInterval=15 -o BatchMode=yes -o IdentitiesOnly=yes $STRICT"
SCP_OPTS="-i $KEY_FILE -P $SSH_PORT -o UserKnownHostsFile=$KH_FILE -o ConnectTimeout=15 -o BatchMode=yes -o IdentitiesOnly=yes $STRICT"

log "检查到 $TARGET 的 SSH 连通性"
if ! ssh $SSH_OPTS "$TARGET" true; then
  die "无法以 $SSH_USER 登录 $DEPLOY_HOST（检查密钥仓库 farwing-deploy.yml 和服务器 authorized_keys）"
fi

log "同步部署文件到 $TARGET:$REMOTE_DIR"
ssh $SSH_OPTS "$TARGET" "sudo -n install -d -o '$SSH_USER' -g '$SSH_USER' -m 0755 '$REMOTE_DIR'"
scp $SCP_OPTS server/deploy/compose.yaml "$TARGET:$REMOTE_DIR/compose.yaml"
scp $SCP_OPTS scripts/ci/remote_deploy_server.sh "$TARGET:$REMOTE_DIR/remote-deploy.sh"

log "在服务器上执行部署（镜像 $IMAGE_REPO:$TAG）"
ssh $SSH_OPTS "$TARGET" \
  "cd '$REMOTE_DIR' && sudo -n env DOCKER_CONFIG='$DOCKER_CONFIG_DIR' FARWING_IMAGE_REPO='$IMAGE_REPO' FARWING_TAG='$TAG' FARWING_DIR='$REMOTE_DIR' sh '$REMOTE_DIR/remote-deploy.sh'"

log "部署完成: $IMAGE_REPO:$TAG"
