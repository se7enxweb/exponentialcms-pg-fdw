# Licensing

Copyright (c) 2026 7x (se7enx.com)
Copyright (C) Exponential Foundation and 7x

exponentialcms-pg-fdw is available under one of three licenses, at your choice:

| SPDX identifier | License | Text |
|---|---|---|
| `MIT` | the MIT License | [LICENSE-MIT](LICENSE-MIT) |
| `LGPL-2.1-or-later` | the GNU Lesser General Public License, version 2.1, or (at your option) any later version | [LICENSE-LGPL-2.1-or-later](LICENSE-LGPL-2.1-or-later) |
| `GPL-2.0-or-later` | the GNU General Public License, version 2, or (at your option) any later version | [LICENSE-GPL-2.0-or-later](LICENSE-GPL-2.0-or-later) |

The SPDX license expression, as `Cargo.toml` and `META.json` state it:

```text
SPDX-License-Identifier: MIT OR LGPL-2.1-or-later OR GPL-2.0-or-later
```

Pick the license that fits your project; you then follow that license only. The same texts are in
[LICENSES/](LICENSES/), named by their SPDX identifiers, and [REUSE.toml](REUSE.toml) applies the expression to
every file of the repository ([REUSE](https://reuse.software/) 3.3).

Contributions are accepted under the same three licenses.

## Dependencies

The built extension also contains Rust crates under their own licenses, among them pgrx (MIT),
supabase-wrappers (Apache-2.0), ureq, serde_json and chrono (MIT OR Apache-2.0). `cargo tree` lists them
all. A binary package therefore carries their terms next to the one you chose for this repository.
