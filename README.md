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

## Other clients

The same contract, generated for other platforms. The contract itself is described in the
[headless guides](https://github.com/se7enxweb/exponential/tree/main/doc/eng-us/headless) and on
[eZpedia](https://ezpedia.exponential.earth/en/exp/headless).

- **TypeScript**: typed client for browsers, Node.js and edge runtimes. `npm install @exponentialcms/client-typescript` from [npm](https://www.npmjs.com/package/@exponentialcms/client-typescript), source [exponentialcms-client-typescript](https://github.com/se7enxweb/exponentialcms-client-typescript).
- **Dart and Flutter**: client for Dart and Flutter apps on every Flutter platform. `dart pub add exponentialcms_client` from [pub.dev](https://pub.dev/packages/exponentialcms_client), source [exponentialcms-client-dart](https://github.com/se7enxweb/exponentialcms-client-dart).
- **PHP**: client for PHP applications. `composer require se7enxweb/exponentialcms-client-php` from [Packagist](https://packagist.org/packages/se7enxweb/exponentialcms-client-php), source [exponentialcms-client-php](https://github.com/se7enxweb/exponentialcms-client-php).
- **Python**: client for Python, also from PyQt and PyGObject applications. `pip install exponentialcms-client` from [PyPI](https://pypi.org/project/exponentialcms-client/), source [exponentialcms-client-python](https://github.com/se7enxweb/exponentialcms-client-python).
- **Swift and Objective-C**: Swift package for Linux and Apple platforms, with an Objective-C bridge and SwiftUI examples. `.package(url: "https://github.com/se7enxweb/exponentialcms-client-swift.git", from: "0.0.2")` from [Swift Package Index](https://swiftpackageindex.com/se7enxweb/exponentialcms-client-swift), source [exponentialcms-client-swift](https://github.com/se7enxweb/exponentialcms-client-swift).
- **.NET (C#)**: client for .NET 8 and .NET Standard 2.0 (.NET Framework 4.6.2+, Unity, MAUI). `dotnet add package ExponentialCMS.Client` from [NuGet](https://www.nuget.org/packages/ExponentialCMS.Client), source [exponentialcms-client-dotnet](https://github.com/se7enxweb/exponentialcms-client-dotnet).
- **PowerShell**: module on the .NET client for Windows PowerShell 5.1 and PowerShell 7. `Install-Module ExponentialCMS` from [PowerShell Gallery](https://www.powershellgallery.com/packages/ExponentialCMS), source [exponentialcms-powershell](https://github.com/se7enxweb/exponentialcms-powershell).
- **Rust**: async client on reqwest and Tokio, with an optional blocking feature ([docs.rs](https://docs.rs/exponentialcms-client/0.0.1/exponentialcms_client/)). `cargo add exponentialcms-client` from [crates.io](https://crates.io/crates/exponentialcms-client), source [exponentialcms-client-rust](https://github.com/se7enxweb/exponentialcms-client-rust).
- **Go**: client on the standard library's net/http. `go get github.com/se7enxweb/exponentialcms-client-go@v0.0.1` from [pkg.go.dev](https://pkg.go.dev/github.com/se7enxweb/exponentialcms-client-go), source [exponentialcms-client-go](https://github.com/se7enxweb/exponentialcms-client-go).
- **Zig**: native client on std.http.Client and std.json for Zig 0.17 and 0.16. `zig fetch --save git+https://github.com/se7enxweb/exponentialcms-client-zig#v0.0.1` from [GitHub releases](https://github.com/se7enxweb/exponentialcms-client-zig/releases), source [exponentialcms-client-zig](https://github.com/se7enxweb/exponentialcms-client-zig).
- **WebAssembly (WASI)**: WASI 0.2 component built from the Rust client on wasi-http, for wasmtime, jco (Node.js and browsers), Spin and wasmCloud. `wkg oci pull ghcr.io/se7enxweb/exponentialcms-client-wasm:0.0.1` from [GitHub Container Registry](https://github.com/se7enxweb/exponentialcms-client-wasm/pkgs/container/exponentialcms-client-wasm), source [exponentialcms-client-wasm](https://github.com/se7enxweb/exponentialcms-client-wasm).
- **Kotlin and Java**: client for Android (API 24+) and the JVM (11+). `implementation("earth.exponential:exponentialcms-client:0.0.1")` from [Maven Central](https://central.sonatype.com/artifact/earth.exponential/exponentialcms-client), source [exponentialcms-client-kotlin](https://github.com/se7enxweb/exponentialcms-client-kotlin).
- **Java**: pure Java client for Java 11+ on java.net.http and Jackson, synchronous and CompletableFuture, with a JPMS module. `implementation("earth.exponential:exponentialcms-client-java:0.0.1")` from [Maven Central](https://central.sonatype.com/artifact/earth.exponential/exponentialcms-client-java), source [exponentialcms-client-java](https://github.com/se7enxweb/exponentialcms-client-java).
- **Ruby**: client for Ruby 3.1+ on Faraday 2. `gem install exponentialcms-client` from [RubyGems](https://rubygems.org/gems/exponentialcms-client), source [exponentialcms-client-ruby](https://github.com/se7enxweb/exponentialcms-client-ruby).
- **Elixir and Erlang**: client on Req and Finch with Telemetry events, and the module exponentialcms for Erlang and rebar3. `{:exponentialcms_client, "~> 0.0.1"}` from [Hex](https://hex.pm/packages/exponentialcms_client), source [exponentialcms-client-elixir](https://github.com/se7enxweb/exponentialcms-client-elixir).
- **Lua**: client for Lua 5.1 to 5.4 and LuaJIT, on OpenResty (lua-resty-http), LuaSocket and Neovim. From [GitHub releases](https://github.com/se7enxweb/exponentialcms-client-lua/releases), source [exponentialcms-client-lua](https://github.com/se7enxweb/exponentialcms-client-lua).
- **Perl**: CPAN distribution for Perl 5.16 and later, on HTTP::Tiny, LWP or Mojo::UserAgent. From [GitHub releases](https://github.com/se7enxweb/exponentialcms-client-perl/releases), source [exponentialcms-client-perl](https://github.com/se7enxweb/exponentialcms-client-perl).
- **Tcl**: package for Tcl 8.6 and 9, on the http and tls packages. From [GitHub releases](https://github.com/se7enxweb/exponentialcms-client-tcl/releases), source [exponentialcms-client-tcl](https://github.com/se7enxweb/exponentialcms-client-tcl).
- **R**: R package on httr2, with content lists as data frames (tibbles when installed). From [GitHub releases](https://github.com/se7enxweb/exponentialcms-client-r/releases), source [exponentialcms-client-r](https://github.com/se7enxweb/exponentialcms-client-r).
- **Julia**: Julia package ExponentialCMS on HTTP.jl and JSON3, with typed results. From [GitHub releases](https://github.com/se7enxweb/exponentialcms-client-julia/releases), source [exponentialcms-client-julia](https://github.com/se7enxweb/exponentialcms-client-julia).
- **D**: DUB package on Phobos (std.net.curl, std.json) for DMD and LDC on Linux, macOS and Windows. From [GitHub releases](https://github.com/se7enxweb/exponentialcms-client-d/releases), source [exponentialcms-client-d](https://github.com/se7enxweb/exponentialcms-client-d).
- **C++/Qt**: library for KDE and other Qt 5 and Qt 6 applications, built with CMake. From [GitHub releases](https://exponential.gateway.scarf.sh/exponentialcms-client-qt/releases), source [exponentialcms-client-qt](https://github.com/se7enxweb/exponentialcms-client-qt).
- **Vala/GObject**: library for GNOME applications, built with Meson. From [GitHub releases](https://exponential.gateway.scarf.sh/exponentialcms-client-vala/releases), source [exponentialcms-client-vala](https://github.com/se7enxweb/exponentialcms-client-vala).
- **Haiku**: native C++ on the Network Kit, with a HaikuPorts recipe. From [GitHub releases](https://exponential.gateway.scarf.sh/exponentialcms-client-haiku/releases), source [exponentialcms-client-haiku](https://github.com/se7enxweb/exponentialcms-client-haiku).
- **Amiga**: C89 library for AmigaOS 3.x with HTTPS through AmiSSL, also AmigaOS 4.x and MorphOS, as LHA archives. From [GitHub releases](https://exponential.gateway.scarf.sh/exponentialcms-client-amiga/releases), source [exponentialcms-client-amiga](https://github.com/se7enxweb/exponentialcms-client-amiga).
- **C++/WinRT**: header-only client for Windows 10 1809+ desktop and packaged apps, with a vcpkg port. From [GitHub releases](https://exponential.gateway.scarf.sh/exponentialcms-client-cppwinrt/releases), source [exponentialcms-client-cppwinrt](https://github.com/se7enxweb/exponentialcms-client-cppwinrt).
- **C++**: standard C++17 library on libcurl and nlohmann/json for Linux, macOS and Windows, with a CMake package, pkg-config, a vcpkg port and a Conan recipe. From [GitHub releases](https://exponential.gateway.scarf.sh/exponentialcms-client-cpp/releases), source [exponentialcms-client-cpp](https://github.com/se7enxweb/exponentialcms-client-cpp).
- **C for Windows**: WinHTTP client from Windows 7 SP1 to 11, with a legacy build for Windows 2000 to Vista. From [GitHub releases](https://exponential.gateway.scarf.sh/exponentialcms-client-win32/releases), source [exponentialcms-client-win32](https://github.com/se7enxweb/exponentialcms-client-win32).
- **C for DOS**: client for 32-bit DOS with DJGPP and Watt-32, TLS through Mbed TLS. From [GitHub releases](https://exponential.gateway.scarf.sh/exponentialcms-client-dos/releases), source [exponentialcms-client-dos](https://github.com/se7enxweb/exponentialcms-client-dos).
- **C for POSIX and embedded systems**: libexponentialcms for Linux, the BSDs, macOS and illumos (libcurl or Mbed TLS) and for ESP-IDF, Zephyr and FreeRTOS with lwIP, with expcat and the curses reader expread; the canonical copy of the shared C core. From [GitHub releases](https://exponential.gateway.scarf.sh/exponentialcms-client-c/releases), source [exponentialcms-client-c](https://github.com/se7enxweb/exponentialcms-client-c).
- **COBOL**: batch programs on fixed-length records generated from the contract: GnuCOBOL 3.x on libexponentialcms (Linux, the BSDs, macOS, Windows) and a z/OS Enterprise COBOL set on the Client Web Enablement Toolkit (HWTHTTP, HWTJSON). From [GitHub releases](https://github.com/se7enxweb/exponentialcms-client-cobol/releases), source [exponentialcms-client-cobol](https://github.com/se7enxweb/exponentialcms-client-cobol).
- **Scala**: client for Scala 3 and 2.13 on sttp client 4 and circe, for any sttp backend (JDK HTTP client, Futures, cats-effect, ZIO). `libraryDependencies += "earth.exponential" %% "exponentialcms-client-scala" % "0.0.1"` from [Maven Central](https://central.sonatype.com/artifact/earth.exponential/exponentialcms-client-scala_3), source [exponentialcms-client-scala](https://github.com/se7enxweb/exponentialcms-client-scala).
- **Flutter example**: a reader app built on the Dart client, source [exponentialcms-example-flutter](https://github.com/se7enxweb/exponentialcms-example-flutter).
- **Swift server example**: a Vapor web server that renders a site and serves JSON for apps, built on the Swift client, source [exponential-swift-server](https://github.com/se7enxweb/exponential-swift-server).

### Tools

- **Command line and shells**: `exp`, the content tree as a file system, with an interactive shell and completion for bash, zsh and fish. `pipx install exponentialcms-cli` from [PyPI](https://pypi.org/project/exponentialcms-cli/), source [exponentialcms-cli](https://github.com/se7enxweb/exponentialcms-cli).
- **DuckDB extension**: table functions exp_children, exp_search, exp_content, exp_resolve and exp_classes, with filter pushdown, paging and secrets. From [GitHub releases](https://github.com/se7enxweb/exponentialcms-duckdb/releases), source [exponentialcms-duckdb](https://github.com/se7enxweb/exponentialcms-duckdb).
- **PostgreSQL foreign data wrapper** (this repo): foreign tables exp_locations, exp_content and exp_search, IMPORT FOREIGN SCHEMA per content class, qual and LIMIT pushdown. From [GitHub releases](https://github.com/se7enxweb/exponentialcms-pg-fdw/releases), source [exponentialcms-pg-fdw](https://github.com/se7enxweb/exponentialcms-pg-fdw).

<img referrerpolicy="no-referrer-when-downgrade" src="https://static.scarf.sh/a.png?x-pxid=869297bb-1dda-405a-a9e2-5536a4422dde" alt="" />

## License

MIT OR LGPL-2.1-or-later OR GPL-2.0-or-later, at your choice: see [LICENSING.md](LICENSING.md).
