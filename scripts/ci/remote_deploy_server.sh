#!/bin/sh
# =============================================================================
# 在腾讯云主机上执行一次 Farwing Server 部署（由 CNB 流水线通过 ssh 触发）。
#
# 流水线先 scp compose.yaml 和本脚本到 /opt/farwing，再以 root 身份执行：
#   DOCKER_CONFIG=<ubuntu 的 docker config>
#   FARWING_IMAGE_REPO=<镜像仓库> FARWING_TAG=<发布 tag>
#   FARWING_DIR=/opt/farwing sh remote-deploy.sh
#
# 注意不要把镜像仓库放到 FARWING_IMAGE 环境变量：compose.yaml 的
# image 字段插值的是 .env 里的 FARWING_IMAGE（完整镜像引用），shell 环境
# 变量优先级更高，传进去会把 .env 覆盖成无 tag 的镜像名，compose 就不会
# 重建容器，健康检查看到的还是旧版本。
#
# 顺序: 拉镜像 -> 停服 -> 备份 data/ -> 换 .env -> 启动 -> /healthz 检查。
# 失败时尝试回滚到上一次运行的镜像；每次部署前的数据备份留在 backups/。
# =============================================================================
set -eu

log() { printf '==> %s\n' "$*"; }
die() { printf '!! %s\n' "$*" >&2; exit 1; }

FARWING_DIR="${FARWING_DIR:-/opt/farwing}"
IMAGE="${FARWING_IMAGE_REPO:?FARWING_IMAGE_REPO is required}"
TAG="${FARWING_TAG:?FARWING_TAG is required}"
FULL_IMAGE="$IMAGE:$TAG"
# 只用 .env 里的完整镜像引用驱动 compose，避免外层环境变量覆盖它。
unset FARWING_IMAGE || true
DATA_DIR="$FARWING_DIR/data"
BACKUP_DIR="$FARWING_DIR/backups"
KEEP_BACKUPS="${KEEP_BACKUPS:-10}"
HEALTH_TIMEOUT="${HEALTH_TIMEOUT:-90}"
# 容器在 host 网络里监听回环 8443；初始化前是自签 HTTPS，初始化成反向代理模式后是 HTTP。
HTTPS_HEALTH="https://127.0.0.1:8443/healthz"
HTTP_HEALTH="http://127.0.0.1:8443/healthz"

cd "$FARWING_DIR"
[ -f compose.yaml ] || die "缺少 $FARWING_DIR/compose.yaml"
command -v docker >/dev/null 2>&1 || die "服务器上找不到 docker"
docker compose version >/dev/null 2>&1 || die "需要 docker compose v2"

mkdir -p "$DATA_DIR" "$BACKUP_DIR"
chown -R 10001:10001 "$DATA_DIR"

set_env() {
  key="$1"; val="$2"
  touch .env
  grep -v "^${key}=" .env > .env.tmp 2>/dev/null || true
  printf '%s=%s\n' "$key" "$val" >> .env.tmp
  mv .env.tmp .env
}

PREV_IMAGE="$(docker inspect --format '{{.Config.Image}}' farwing-server 2>/dev/null || true)"
log "当前运行镜像: ${PREV_IMAGE:-（无，首次部署）}"

log "拉取 $FULL_IMAGE"
if ! docker pull "$FULL_IMAGE"; then
  printf '!! 拉取镜像失败。检查 CNB 制品库登录（DOCKER_CONFIG 指向的 config.json）和镜像 tag。\n' >&2
  exit 1
fi

# 先切 .env 再停止旧容器：compose 的 stop 也需要合法的 FARWING_IMAGE。
set_env FARWING_IMAGE "$FULL_IMAGE"
docker compose stop || true

if [ -n "$(ls -A "$DATA_DIR" 2>/dev/null || true)" ]; then
  backup="$BACKUP_DIR/data-$(date +%Y%m%d-%H%M%S)-before-$TAG.tgz"
  log "备份数据到 $backup"
  if ! tar -czf "$backup" -C "$DATA_DIR" .; then
    rm -f "$backup"
    if [ -n "$PREV_IMAGE" ]; then
      log "备份失败，恢复旧镜像 $PREV_IMAGE"
      set_env FARWING_IMAGE "$PREV_IMAGE"
      docker compose up -d --remove-orphans || true
    fi
    die "数据备份失败，已停止本次部署"
  fi
  # 只保留最近 $KEEP_BACKUPS 份
  ls -1t "$BACKUP_DIR"/data-*.tgz 2>/dev/null | tail -n +"$((KEEP_BACKUPS + 1))" | while IFS= read -r old; do rm -f "$old"; done
else
  log "数据目录为空（首次部署），跳过备份"
fi

rollback() {
  if [ -n "$PREV_IMAGE" ]; then
    log "回滚到 $PREV_IMAGE"
    set_env FARWING_IMAGE "$PREV_IMAGE"
    docker compose up -d --remove-orphans --force-recreate || true
  else
    log "没有上一版镜像可回滚；数据备份在 $BACKUP_DIR"
  fi
}

health_ok() {
  curl -kfsS --max-time 3 "$HTTPS_HEALTH" >/dev/null 2>&1 && return 0
  curl -fsS --max-time 3 "$HTTP_HEALTH" >/dev/null 2>&1
}

log "启动 $FULL_IMAGE"
if ! docker compose up -d --remove-orphans --force-recreate; then
  docker compose logs --tail=80 farwing-server >&2 || true
  rollback
  die "容器启动失败"
fi

log "等待 /healthz（最多 ${HEALTH_TIMEOUT}s）"
deadline=$(( $(date +%s) + HEALTH_TIMEOUT ))
while ! health_ok; do
  if [ "$(date +%s)" -ge "$deadline" ]; then
    docker compose logs --tail=120 farwing-server >&2 || true
    rollback
    die "部署失败：新版本未在 ${HEALTH_TIMEOUT}s 内通过健康检查"
  fi
  sleep 2
done

log "容器状态"
docker compose ps
docker image prune -f >/dev/null 2>&1 || true
log "部署完成: $FULL_IMAGE"
