#!/bin/sh
# Обёртка запуска KDDV: пути Python и каталога с кодом подставляет nix при сборке.
#
# KDDV_SITE — каталог с собранным вьюером (см. install-viewer.py).
# По умолчанию — рабочий каталог разработки, а не /nix/store: сборка вьюера
# в пакет не входит.
: "${KDDV_SITE:=$HOME/Work/kddv/www}"
export KDDV_SITE
exec @python@ @site@/server.py "$@"
