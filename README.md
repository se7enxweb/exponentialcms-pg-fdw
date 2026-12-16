# exponential_fdw

[![CI](https://github.com/se7enxweb/exponentialcms-pg-fdw/actions/workflows/ci.yml/badge.svg)](https://github.com/se7enxweb/exponentialcms-pg-fdw/actions/workflows/ci.yml) [![License: MIT OR LGPL-2.1-or-later OR GPL-2.0-or-later](https://img.shields.io/badge/license-MIT%20OR%20LGPL--2.1--or--later%20OR%20GPL--2.0--or--later-blue)](LICENSING.md)

A PostgreSQL foreign data wrapper for the content REST API of [Exponential](https://github.com/se7enxweb/exponential)
(`/api/content/v1`). The content tree, single content items, the search of the site and every content class become
foreign tables you can query, join and copy with SQL. Written in Rust with [pgrx](https://github.com/pgcentralfoundation/pgrx)
and [supabase-wrappers](https://github.com/supabase/wrappers); PostgreSQL 13 to 18; read-only.

## Install

Download the package for your PostgreSQL major from the [releases](https://github.com/se7enxweb/exponentialcms-pg-fdw/releases)
(Linux x86-64) and copy its `usr/` tree over `/`:

```sh
tar -xzf exponential_fdw-0.0.1-pg17-linux-amd64.tar.gz
sudo cp -r exponential_fdw-0.0.1-pg17-linux-amd64/usr/* /usr/
```

Or build it: install Rust and `cargo install --locked cargo-pgrx --version 0.19.2`, then
`cargo pgrx install --release --no-default-features --features pg17 --pg-config $(which pg_config)`.

## Use

```sql
CREATE EXTENSION exponential_fdw;

CREATE SERVER demo FOREIGN DATA WRAPPER exponential_fdw
  OPTIONS (base_url 'https://demo.exponential.earth/api/content/v1');

-- optional: a personal API key (expk_...) or an OAuth2 access token
CREATE USER MAPPING FOR CURRENT_USER SERVER demo OPTIONS (token 'expk_...');

CREATE SCHEMA exp;
IMPORT FOREIGN SCHEMA classes FROM SERVER demo INTO exp;

SELECT id, class_identifier, name, modified FROM exp.exp_locations WHERE parent_location_id = 2;
SELECT class_identifier, count(*) FROM exp.exp_locations WHERE subtree_of = 97 AND max_depth = 3 GROUP BY 1;
SELECT id, name FROM exp.exp_search WHERE q = 'healthy' LIMIT 5;
SELECT id, name, url FROM exp.exp_content WHERE path = '/';
```

[examples/demo.sql](examples/demo.sql) is what CI runs against the demo site; the job summary of each CI run shows
its output.

### Server and user mapping options

| Option | Where | |
|---|---|---|
| `base_url` | server, required | the API, e.g. `https://www.example.com/api/content/v1` |
| `lang` | server, table | the translation to read (`eng-GB`); default: the languages of the siteaccess |
| `page_size` | server | items per request (default 50, at most the site's `MaxLimit`) |
| `timeout` | server | seconds per request (default 30) |
| `token` | user mapping | sent as `Authorization: Bearer`; without it requests run as the anonymous user |

A `token` on the server is accepted too, but every user then shares it; prefer the user mapping.

### Tables

Every table has the same columns:

| Column | Type | From the API |
|---|---|---|
| `id`, `remote_id`, `class_identifier`, `class_name`, `name` | bigint, text | the content |
| `language`, `languages`, `main_language` | text, text[] | translations |
| `published`, `modified` | timestamptz | |
| `owner_id`, `section_id`, `main_location_id` | bigint | |
| `location_id`, `parent_location_id`, `depth`, `path_string`, `priority`, `hidden`, `invisible`, `url_alias` | | the location |
| `url`, `href` | text | the page on the site, the item in the API |
| `fields` | jsonb | all fields |
| `raw` | jsonb | the whole item |
| `subtree_of`, `max_depth`, `q`, `path` | | query columns, see below |

The table option `kind` says where the rows come from:

| `kind` | Requests | Needs |
|---|---|---|
| `locations` (default) | `/locations/{id}/children` | nothing: default the children of `root_location_id` (2) |
| `content` | `/content/{id}`, `/content/remote/{remoteId}`, `/locations/{id}`, `/resolve` | `id`, `remote_id`, `location_id` or `path` in WHERE |
| `search` | `/search` | `q = '<words>'` in WHERE |
| `class` | children with `class=` (option `class`) | default ten levels below `root_location_id` |

A class table that IMPORT FOREIGN SCHEMA creates with a token has one more column per field of the class:
`ezstring` and `eztext` as text, `ezinteger` bigint, `ezfloat` double precision, `ezboolean` boolean, `ezdate` and
`ezdatetime` timestamptz, every other datatype jsonb. A field named like one of the columns above is called
`field_<identifier>`. You may change a column's type: text, integers, floats, boolean, timestamps, jsonb, text[] and
bigint[] are filled from the JSON value (rich text as its plain text in a text column).

### IMPORT FOREIGN SCHEMA

- With a token that may read the schema (`/classes`): one typed table per class, named by its identifier.
  `LIMIT TO (...)` and `EXCEPT (...)` take table names or class identifiers.
- Without one (the classes are readable for signed-in requests only by default): `exp_locations`, `exp_content` and
  `exp_search`, plus one table with the fields as `jsonb` for each class named in `LIMIT TO`.
- `IMPORT FOREIGN SCHEMA generic ...` always creates the three generic tables.

### What is pushed down

| WHERE | Request |
|---|---|
| `id = n`, `id IN (...)` | `/content/{id}` each; a missing or unreadable id is no row |
| `remote_id`, `location_id` (`=`, `IN`) | `/content/remote/{remoteId}`, `/locations/{id}` |
| `path = '/news'` | `/resolve?path=` |
| `parent_location_id = n` | children of `n`, one level |
| `subtree_of = n` and `max_depth = d` | children of `n`, `d` levels (1 to 10; default 1, class tables 10) |
| `class_identifier = 'x'`, `IN (...)` | `class=x,y` |
| `language = 'eng-GB'` | `lang=` |
| `q = 'words'` | `/search?q=` (with `subtree_of` as `parentLocationId`) |
| `modified >= t`, `modified > t` | `sort=MODIFIED&order=DESC`, and paging stops at the first older item (children only) |
| `LIMIT n [OFFSET m]` | the first page asks for `n + m` items (at most `page_size`) |

PostgreSQL checks every condition again on the rows it gets, so a condition that is not pushed down (`name LIKE`,
`published <`) is still right, only slower. LIMIT only sizes the first page: the next pages are requested when
PostgreSQL asks for more rows, so a LIMIT above a local filter or a join never cuts the result short. Pages follow
`nextCursor`. A 429 or 503 answer is retried up to three times after its `Retry-After` (at most 30 s each).

The query columns are not in the answers: `subtree_of`, `max_depth`, `q` and `path` give back on every row what the
WHERE clause asked for, so that PostgreSQL's recheck passes.

## Development

Builds and tests run on GitHub Actions ([ci.yml](.github/workflows/ci.yml)): rustfmt, clippy and the pgrx tests for
PostgreSQL 13 to 18 against [tests/mock/server.py](tests/mock/server.py), a mock of the API (Python standard library),
and the demo queries against the public demo site. Locally:

```sh
python3 tests/mock/server.py 8787 &
cargo pgrx test --no-default-features --features pg17 pg17
```

Tags `v<version>` build a package per PostgreSQL major and the GitHub release
([release.yml](.github/workflows/release.yml)); `scripts/check-versions.py` keeps `Cargo.toml`, `META.json`,
the wrapper's metadata and `CHANGELOG.md` on one version.

## License

MIT OR LGPL-2.1-or-later OR GPL-2.0-or-later, at your choice: see [LICENSING.md](LICENSING.md).
