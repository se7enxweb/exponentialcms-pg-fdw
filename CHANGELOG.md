# Changelog

## 0.0.1

- Added: `exponential_fdw`, a PostgreSQL foreign data wrapper for the content REST API of Exponential
  (`/api/content/v1`, the kernel's core contract), written in Rust with pgrx 0.19 and supabase-wrappers, for
  PostgreSQL 13 to 18.
- Added: Server options `base_url`, `lang`, `page_size` and `timeout`; the user mapping option `token` (a personal
  API key `expk_...` or an OAuth2 access token, sent as a bearer token).
- Added: Table kinds `locations`, `content`, `search` and `class`, with the same columns for all: the content and
  location metadata as typed columns, the fields as `jsonb`, the whole answer as `raw`, and the query columns
  `subtree_of`, `max_depth`, `q` and `path`.
- Added: Pushdown of `id`, `remote_id`, `location_id` and `path` (single requests, `=` and `IN`),
  `parent_location_id`, `subtree_of` and `max_depth` (children to ten levels), `class_identifier` (`=` and `IN`),
  `language`, `q` (search) and `modified >` / `>=` (newest first, paging stops at the first older item); LIMIT sizes
  the first page, and the next pages follow `nextCursor` only when PostgreSQL asks for more rows.
- Added: IMPORT FOREIGN SCHEMA: one typed table per content class when the token may read the classes
  (`ezstring`/`eztext` text, `ezinteger` bigint, `ezfloat` double precision, `ezboolean` boolean,
  `ezdate`/`ezdatetime` timestamptz, others jsonb); without it the three generic tables, or one JSONB table per class
  named in LIMIT TO. LIMIT TO and EXCEPT are honored; the remote schema `generic` always gives the generic tables.
- Added: Retries of 429 and 503 answers after `Retry-After`; a missing key (404) is no row; other problem documents
  (RFC 9457) become errors that name the status, code and detail.
- Added: Tests with pgrx against a mock server of the API in the repository, CI for PostgreSQL 13 to 18 on GitHub
  Actions with example queries against the public demo site, release packages per PostgreSQL major for Linux x86-64,
  and a PGXN `META.json`.
