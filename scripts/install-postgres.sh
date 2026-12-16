#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR LGPL-2.1-or-later OR GPL-2.0-or-later
# Installs PostgreSQL <major> with its server headers from apt.postgresql.org on an Ubuntu runner and makes the
# extension directories writable, so cargo pgrx can install into them without sudo.
set -euo pipefail
PG="${1:?usage: install-postgres.sh <major>}"
sudo apt-get remove -y -qq 'postgresql*' >/dev/null 2>&1 || true
sudo apt-get install -y -qq curl ca-certificates build-essential pkg-config libssl-dev libclang-dev >/dev/null
sudo install -d /usr/share/postgresql-common/pgdg
sudo curl -fsSo /usr/share/postgresql-common/pgdg/apt.postgresql.org.asc https://www.postgresql.org/media/keys/ACCC4CF8.asc
. /etc/os-release
echo "deb [signed-by=/usr/share/postgresql-common/pgdg/apt.postgresql.org.asc] https://apt.postgresql.org/pub/repos/apt ${VERSION_CODENAME}-pgdg main" \
  | sudo tee /etc/apt/sources.list.d/pgdg.list >/dev/null
sudo apt-get update -qq
sudo apt-get install -y -qq "postgresql-${PG}" "postgresql-server-dev-${PG}" "postgresql-client-${PG}" >/dev/null
PGC="/usr/lib/postgresql/${PG}/bin/pg_config"
sudo chmod a+rwx "$("$PGC" --pkglibdir)" "$("$PGC" --sharedir)/extension" /var/run/postgresql/
"$PGC" --version
