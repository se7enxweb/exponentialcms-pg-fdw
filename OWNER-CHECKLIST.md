# Owner checklist: PGXN

State (2026-12-16): `exponential_fdw` 0.0.1 is released on GitHub with a package per PostgreSQL major (13 to 18,
Linux x86-64) and a source bundle for PGXN (`exponential_fdw-<version>-pgxn.zip`). It is **not** on PGXN; that is
the owner's step.

1. **A PGXN account**: request one at <https://manager.pgxn.org/account/register> (moderated; the nickname becomes the
   maintainer id). If the nickname is not `7x`, change `maintainer` in `META.json` to `Name <mail>` as registered,
   in a commit before the next tag.
2. **Upload**: on <https://manager.pgxn.org/upload> upload `exponential_fdw-<version>-pgxn.zip` from the GitHub
   release. PGXN validates `META.json` (meta-spec 1.0.0) and refuses a version it already has: like a tag, a PGXN
   release can never be replaced.
3. **Builds from PGXN** need Rust and cargo-pgrx 0.19.2 on the installing machine (`pgxn install` runs no cargo by
   itself); the README says so. Binary users take the GitHub release packages instead.
4. **License review** (optional): the binary packages contain supabase-wrappers under Apache-2.0 next to the
   MIT OR LGPL-2.1-or-later OR GPL-2.0-or-later of this repository (see LICENSING.md, Dependencies).
5. **.deb/.rpm** packages are not built; add them to `release.yml` if they are wanted.
6. **PostgreSQL 19**: pgrx 0.19.2 supports it, supabase-wrappers 0.2.4 not yet; add `pg19` to the features and the
   CI matrices when a supabase-wrappers release does.
