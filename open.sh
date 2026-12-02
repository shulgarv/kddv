#!/usr/bin/env bash
# Запуск KDDV: поднять сервис пользователя, дождаться порта 3000,
# открыть адрес в браузере. Браузер можно переопределить: KDDV_BROWSER=...
set -euo pipefail
systemctl --user start kddv-local.service
for attempt in {1..50}; do
  if curl --silent --fail --output /dev/null http://127.0.0.1:3000/localbasic; then
    exec "${KDDV_BROWSER:-xdg-open}" http://127.0.0.1:3000/localbasic
  fi
  sleep 0.1
done
echo 'KDDV не запустился. Подробности: journalctl --user -u kddv-local.service -n 30' >&2
exit 1
