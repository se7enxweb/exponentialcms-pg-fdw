//! The foreign data wrapper: options, the scan with its pushdown, and IMPORT FOREIGN SCHEMA.

use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, c_void};

use pgrx::JsonB;
use pgrx::list::List;
use pgrx::pg_sys;
use pgrx::pg_sys::panic::ErrorReport;
use pgrx::prelude::{Timestamp, TimestampWithTimeZone};
use pgrx::{PgSqlErrorCode, check_for_interrupts};
use serde_json::Value;
use supabase_wrappers::prelude::*;

use crate::api::{ApiError, Client, Page, encode_segment, parse_time_micros};
use crate::schema;

/// Microseconds between 1970-01-01 and 2000-01-01, the epoch of PostgreSQL timestamps.
const PG_EPOCH_OFFSET_MICROS: i64 = 946_684_800_000_000;
const DEFAULT_PAGE_SIZE: i64 = 50;
const DEFAULT_TIMEOUT: u64 = 30;
const DEFAULT_ROOT: i64 = 2;
/// The deepest the API lists in one request (`depth` 1..10).
const MAX_API_DEPTH: i64 = 10;

pub enum ExpFdwError {
    Options(OptionsError),
    Api(ApiError),
    Query(String),
}

impl From<OptionsError> for ExpFdwError {
    fn from(e: OptionsError) -> Self {
        ExpFdwError::Options(e)
    }
}

impl From<ApiError> for ExpFdwError {
    fn from(e: ApiError) -> Self {
        ExpFdwError::Api(e)
    }
}

impl From<ExpFdwError> for ErrorReport {
    fn from(e: ExpFdwError) -> Self {
        match e {
            ExpFdwError::Options(o) => o.into(),
            ExpFdwError::Api(a) => ErrorReport::new(
                PgSqlErrorCode::ERRCODE_FDW_ERROR,
                format!("exponential_fdw: {a}"),
                "",
            ),
            ExpFdwError::Query(m) => ErrorReport::new(
                PgSqlErrorCode::ERRCODE_FDW_INVALID_OPTION_NAME,
                format!("exponential_fdw: {m}"),
                "",
            ),
        }
    }
}

type ExpResult<T> = Result<T, ExpFdwError>;

/// Where the rows of a scan come from.
#[derive(Debug, Clone, PartialEq)]
enum Source {
    /// `/locations/{location}/children`, `depth` levels deep.
    Children {
        location: i64,
        depth: i64,
        classes: Option<String>,
        newest_first: bool,
    },
    /// `/search?q=`.
    Search {
        q: String,
        classes: Option<String>,
        subtree: Option<i64>,
    },
    /// Single objects: `/content/{id}`, `/content/remote/{remoteId}`, `/locations/{id}`, `/resolve?path=`.
    Single(Vec<String>, Vec<(&'static str, String)>),
}

/// What the WHERE clause gave us.
#[derive(Debug, Default, Clone)]
struct Pushed {
    ids: Vec<i64>,
    remote_ids: Vec<String>,
    location_ids: Vec<i64>,
    paths: Vec<String>,
    parent: Option<i64>,
    subtree: Option<i64>,
    max_depth: Option<i64>,
    classes: Vec<String>,
    language: Option<String>,
    q: Option<String>,
    /// `modified > x` (exclusive) or `modified >= x`, in microseconds since 1970.
    modified_after: Option<(i64, bool)>,
}

fn cell_i64(c: &Cell) -> Option<i64> {
    match c {
        Cell::I8(v) => Some(*v as i64),
        Cell::I16(v) => Some(*v as i64),
        Cell::I32(v) => Some(*v as i64),
        Cell::I64(v) => Some(*v),
        Cell::String(s) => s.trim().parse().ok(),
        Cell::Numeric(n) => n.to_string().parse().ok(),
        _ => None,
    }
}

fn cell_string(c: &Cell) -> Option<String> {
    match c {
        Cell::String(s) => Some(s.clone()),
        _ => None,
    }
}

fn cell_unix_micros(c: &Cell) -> Option<i64> {
    match c {
        Cell::Timestamptz(t) => {
            let pg: pg_sys::TimestampTz = (*t).into();
            Some(pg + PG_EPOCH_OFFSET_MICROS)
        }
        Cell::Timestamp(t) => {
            let tz: TimestampWithTimeZone = (*t).into();
            let pg: pg_sys::TimestampTz = tz.into();
            Some(pg + PG_EPOCH_OFFSET_MICROS)
        }
        Cell::String(s) => parse_time_micros(s),
        _ => None,
    }
}

/// The values of an `=` qual or an `IN (...)` / `= ANY(...)` qual.
fn eq_values(q: &Qual) -> Option<Vec<Cell>> {
    if q.operator != "=" {
        return None;
    }
    match &q.value {
        Value_::Cell(c) if !q.use_or => Some(vec![c.clone()]),
        Value_::Array(a) if q.use_or => Some(a.clone()),
        _ => None,
    }
}

use supabase_wrappers::prelude::Value as Value_;

fn collect_quals(quals: &[Qual]) -> Pushed {
    let mut p = Pushed::default();
    for q in quals {
        let eq = eq_values(q);
        match (q.field.as_str(), eq) {
            ("id", Some(v)) => p.ids = v.iter().filter_map(cell_i64).collect(),
            ("remote_id", Some(v)) => p.remote_ids = v.iter().filter_map(cell_string).collect(),
            ("location_id", Some(v)) => p.location_ids = v.iter().filter_map(cell_i64).collect(),
            ("path", Some(v)) => p.paths = v.iter().filter_map(cell_string).collect(),
            ("parent_location_id", Some(v)) if v.len() == 1 => p.parent = cell_i64(&v[0]),
            ("subtree_of", Some(v)) if v.len() == 1 => p.subtree = cell_i64(&v[0]),
            ("max_depth", Some(v)) if v.len() == 1 => p.max_depth = cell_i64(&v[0]),
            ("class_identifier", Some(v)) => p.classes = v.iter().filter_map(cell_string).collect(),
            ("language", Some(v)) if v.len() == 1 => p.language = cell_string(&v[0]),
            ("q", Some(v)) if v.len() == 1 => p.q = cell_string(&v[0]),
            ("modified", None) if !q.use_or => {
                if let Value_::Cell(c) = &q.value {
                    let inclusive = match q.operator.as_str() {
                        ">=" => Some(true),
                        ">" => Some(false),
                        _ => None,
                    };
                    if let (Some(inc), Some(t)) = (inclusive, cell_unix_micros(c)) {
                        p.modified_after = Some((t, !inc));
                    }
                }
            }
            _ => {}
        }
    }
    p
}

/// Table options of a foreign table, with their defaults.
#[derive(Debug, Clone)]
struct TableOptions {
    kind: String,
    class: Option<String>,
    root: i64,
    max_depth: Option<i64>,
    lang: Option<String>,
}

impl TableOptions {
    fn from_map(m: &HashMap<String, String>) -> ExpResult<Self> {
        let kind = m.get("kind").cloned().unwrap_or_else(|| "locations".into());
        if !schema::TABLE_KINDS.contains(&kind.as_str()) {
            return Err(ExpFdwError::Query(format!(
                "table option kind '{kind}' is not one of {}",
                schema::TABLE_KINDS.join(", ")
            )));
        }
        let num = |k: &str| -> ExpResult<Option<i64>> {
            match m.get(k) {
                None => Ok(None),
                Some(v) => v.parse::<i64>().map(Some).map_err(|_| {
                    ExpFdwError::Query(format!("table option {k} '{v}' is not a number"))
                }),
            }
        };
        let class = m.get("class").cloned();
        if kind == "class" && class.is_none() {
            return Err(ExpFdwError::Query(
                "a table of kind 'class' needs the option class".into(),
            ));
        }
        Ok(TableOptions {
            kind,
            class,
            root: num("root_location_id")?.unwrap_or(DEFAULT_ROOT),
            max_depth: num("max_depth")?,
            lang: m.get("lang").cloned(),
        })
    }
}

/// Decides the requests of a scan from the table options and the pushed-down quals.
fn plan(t: &TableOptions, p: &Pushed) -> ExpResult<Source> {
    // single objects by key, whatever the kind of the table
    if !p.ids.is_empty() {
        return Ok(Source::Single(
            p.ids.iter().map(|i| format!("/content/{i}")).collect(),
            Vec::new(),
        ));
    }
    if !p.remote_ids.is_empty() {
        return Ok(Source::Single(
            p.remote_ids
                .iter()
                .map(|r| format!("/content/remote/{}", encode_segment(r)))
                .collect(),
            Vec::new(),
        ));
    }
    if !p.location_ids.is_empty() {
        return Ok(Source::Single(
            p.location_ids
                .iter()
                .map(|i| format!("/locations/{i}"))
                .collect(),
            Vec::new(),
        ));
    }
    if !p.paths.is_empty() {
        let mut paths = Vec::new();
        let mut queries = Vec::new();
        for path in &p.paths {
            paths.push("/resolve".to_string());
            queries.push(("path", path.clone()));
        }
        return Ok(Source::Single(paths, queries));
    }

    let mut classes: Vec<String> = p.classes.clone();
    if let Some(c) = &t.class {
        if !classes.is_empty() && !classes.iter().any(|x| x == c) {
            // the WHERE clause asks for other classes than the table holds: nothing matches
            return Ok(Source::Single(Vec::new(), Vec::new()));
        }
        classes = vec![c.clone()];
    }
    let classes = if classes.is_empty() {
        None
    } else {
        Some(classes.join(","))
    };

    if let Some(q) = &p.q {
        return Ok(Source::Search {
            q: q.clone(),
            classes,
            subtree: p.subtree,
        });
    }
    match t.kind.as_str() {
        "search" => Err(ExpFdwError::Query(
            "a search table needs WHERE q = '<words>'".into(),
        )),
        "content" => Err(ExpFdwError::Query(
            "a content table needs WHERE id = ..., remote_id = ..., location_id = ... or path = ... (or use a locations table)"
                .into(),
        )),
        _ => {
            let (location, default_depth) = match (p.subtree, p.parent) {
                (Some(s), _) => (s, 1),
                (None, Some(parent)) => (parent, 1),
                (None, None) => (
                    t.root,
                    if t.kind == "class" { MAX_API_DEPTH } else { 1 },
                ),
            };
            let depth = if p.subtree.is_some() || p.parent.is_none() {
                p.max_depth.or(t.max_depth).unwrap_or(default_depth)
            } else {
                1
            };
            if !(1..=MAX_API_DEPTH).contains(&depth) {
                return Err(ExpFdwError::Query(format!(
                    "max_depth must be between 1 and {MAX_API_DEPTH}, not {depth}"
                )));
            }
            Ok(Source::Children {
                location,
                depth,
                classes,
                newest_first: p.modified_after.is_some(),
            })
        }
    }
}

#[wrappers_fdw(
    version = "0.0.1",
    author = "7x",
    website = "https://github.com/se7enxweb/exponentialcms-pg-fdw",
    error_type = "ExpFdwError"
)]
pub(crate) struct ExponentialFdw {
    client: Client,
    lang: Option<String>,
    page_size: i64,

    // scan state
    source: Option<Source>,
    scan_lang: Option<String>,
    first_page: i64,
    columns: Vec<Column>,
    echo_subtree: Option<i64>,
    echo_depth: Option<i64>,
    echo_q: Option<String>,
    echo_path: Option<String>,
    modified_after: Option<(i64, bool)>,
    buffer: VecDeque<Value>,
    cursor: Option<String>,
    started: bool,
    done: bool,
}

/// The options of the user mapping of the current user for a server (or of PUBLIC), if there is one.
fn user_mapping_options(server_oid: pg_sys::Oid) -> HashMap<String, String> {
    let mut out = HashMap::new();
    unsafe {
        let user = pg_sys::GetUserId();
        let mut found = false;
        for uid in [user, pg_sys::Oid::INVALID] {
            let tup = pg_sys::SearchSysCache2(
                pg_sys::SysCacheIdentifier::USERMAPPINGUSERSERVER as _,
                uid.into(),
                server_oid.into(),
            );
            if !tup.is_null() {
                pg_sys::ReleaseSysCache(tup);
                found = true;
                break;
            }
        }
        if !found {
            return out;
        }
        let um = pg_sys::GetUserMapping(user, server_oid);
        if um.is_null() {
            return out;
        }
        pgrx::memcx::current_context(|mcx| {
            if let Some(list) = List::<*mut c_void>::downcast_ptr_in_memcx((*um).options, mcx) {
                for opt in list.iter() {
                    let opt = *opt as *mut pg_sys::DefElem;
                    let name = CStr::from_ptr((*opt).defname).to_string_lossy().to_string();
                    let value = CStr::from_ptr(pg_sys::defGetString(opt))
                        .to_string_lossy()
                        .to_string();
                    out.insert(name, value);
                }
            }
        });
    }
    out
}

impl ExponentialFdw {
    fn fetch_next(&mut self) -> ExpResult<()> {
        let Some(source) = self.source.clone() else {
            self.done = true;
            return Ok(());
        };
        let mut lang = Vec::new();
        if let Some(l) = self.scan_lang.clone().or_else(|| self.lang.clone()) {
            lang.push(("lang", l));
        }
        match source {
            Source::Single(paths, queries) => {
                // all of them at once: there are only a few
                for (i, path) in paths.iter().enumerate() {
                    check_for_interrupts!();
                    let mut query = lang.clone();
                    if let Some((k, v)) = queries.get(i) {
                        query.push((k, v.clone()));
                    }
                    match self.client.get(path, &query) {
                        Ok(v) => self.buffer.push_back(v),
                        // a key that does not exist (or may not be read) is no row, not an error
                        Err(ApiError::Status { status: 404, .. }) => {}
                        Err(e) => return Err(e.into()),
                    }
                }
                self.done = true;
            }
            Source::Children {
                location,
                depth,
                classes,
                newest_first,
            } => {
                let mut query = lang;
                query.push(("limit", self.next_limit().to_string()));
                query.push(("depth", depth.to_string()));
                if let Some(c) = classes {
                    query.push(("class", c));
                }
                if newest_first {
                    query.push(("sort", "MODIFIED".into()));
                    query.push(("order", "DESC".into()));
                }
                let page = self.page(&format!("/locations/{location}/children"), query)?;
                self.take(page);
            }
            Source::Search {
                q,
                classes,
                subtree,
            } => {
                let mut query = lang;
                query.push(("q", q));
                query.push(("limit", self.next_limit().to_string()));
                if let Some(c) = classes {
                    query.push(("class", c));
                }
                if let Some(s) = subtree {
                    query.push(("parentLocationId", s.to_string()));
                }
                let page = self.page("/search", query)?;
                self.take(page);
            }
        }
        self.started = true;
        Ok(())
    }

    fn next_limit(&self) -> i64 {
        if self.started {
            self.page_size
        } else {
            self.first_page
        }
    }

    fn page(&self, path: &str, mut query: Vec<(&'static str, String)>) -> ExpResult<Page> {
        if let Some(c) = &self.cursor {
            query.push(("cursor", c.clone()));
        }
        Ok(self.client.page(path, &query)?)
    }

    fn take(&mut self, page: Page) {
        let empty = page.items.is_empty();
        self.buffer.extend(page.items);
        self.cursor = page.next_cursor;
        if self.cursor.is_none() || empty {
            self.done = true;
        }
    }

    fn fill_row(&self, item: &Value, row: &mut Row) {
        for col in &self.columns {
            let cell = match col.name.as_str() {
                "subtree_of" => self.echo_subtree.map(|v| typed_int(v, col)),
                "max_depth" => self.echo_depth.map(|v| typed_int(v, col)),
                "q" => self.echo_q.clone().map(Cell::String),
                "path" => self.echo_path.clone().map(Cell::String),
                name => schema::value_for_column(item, name).and_then(|v| to_cell(v, col)),
            };
            row.push(&col.name, cell);
        }
    }
}

fn typed_int(v: i64, col: &Column) -> Cell {
    if col.type_oid == pg_sys::INT4OID {
        Cell::I32(v as i32)
    } else if col.type_oid == pg_sys::INT2OID {
        Cell::I16(v as i16)
    } else {
        Cell::I64(v)
    }
}

/// A JSON value as the cell of a column of the given type; null and values that do not fit are NULL.
pub(crate) fn to_cell(v: &Value, col: &Column) -> Option<Cell> {
    if v.is_null() {
        return None;
    }
    let t = col.type_oid;
    if t == pg_sys::TEXTOID || t == pg_sys::VARCHAROID || t == pg_sys::BPCHAROID {
        return Some(Cell::String(match v {
            Value::String(s) => s.clone(),
            // rich text: its plain text
            Value::Object(o) if o.get("text").is_some_and(Value::is_string) => {
                o["text"].as_str().unwrap_or_default().to_string()
            }
            other => other.to_string(),
        }));
    }
    if t == pg_sys::JSONBOID {
        return Some(Cell::Json(JsonB(v.clone())));
    }
    if t == pg_sys::INT8OID || t == pg_sys::INT4OID || t == pg_sys::INT2OID {
        let n = match v {
            Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
            Value::String(s) => s.trim().parse().ok(),
            Value::Bool(b) => Some(*b as i64),
            _ => None,
        }?;
        return Some(typed_int(n, col));
    }
    if t == pg_sys::FLOAT8OID || t == pg_sys::FLOAT4OID {
        let f = match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        }?;
        return Some(if t == pg_sys::FLOAT4OID {
            Cell::F32(f as f32)
        } else {
            Cell::F64(f)
        });
    }
    if t == pg_sys::BOOLOID {
        return match v {
            Value::Bool(b) => Some(Cell::Bool(*b)),
            Value::Number(n) => n.as_i64().map(|i| Cell::Bool(i != 0)),
            _ => None,
        };
    }
    if t == pg_sys::TIMESTAMPTZOID || t == pg_sys::TIMESTAMPOID {
        let micros = match v {
            Value::String(s) => parse_time_micros(s),
            // a Unix time in seconds
            Value::Number(n) => n.as_i64().map(|s| s * 1_000_000),
            _ => None,
        }?;
        let tz = TimestampWithTimeZone::try_from(micros - PG_EPOCH_OFFSET_MICROS).ok()?;
        return Some(if t == pg_sys::TIMESTAMPOID {
            Cell::Timestamp(Timestamp::from(tz))
        } else {
            Cell::Timestamptz(tz)
        });
    }
    if t == pg_sys::TEXTARRAYOID {
        return match v {
            Value::Array(a) => Some(Cell::StringArray(
                a.iter()
                    .map(|x| match x {
                        Value::Null => None,
                        Value::String(s) => Some(s.clone()),
                        other => Some(other.to_string()),
                    })
                    .collect(),
            )),
            _ => None,
        };
    }
    if t == pg_sys::INT8ARRAYOID {
        return match v {
            Value::Array(a) => Some(Cell::I64Array(a.iter().map(Value::as_i64).collect())),
            _ => None,
        };
    }
    None
}

fn unsupported_column(col: &Column) -> bool {
    let t = col.type_oid;
    ![
        pg_sys::TEXTOID,
        pg_sys::VARCHAROID,
        pg_sys::BPCHAROID,
        pg_sys::JSONBOID,
        pg_sys::INT8OID,
        pg_sys::INT4OID,
        pg_sys::INT2OID,
        pg_sys::FLOAT8OID,
        pg_sys::FLOAT4OID,
        pg_sys::BOOLOID,
        pg_sys::TIMESTAMPTZOID,
        pg_sys::TIMESTAMPOID,
        pg_sys::TEXTARRAYOID,
        pg_sys::INT8ARRAYOID,
    ]
    .contains(&t)
}

impl ForeignDataWrapper<ExpFdwError> for ExponentialFdw {
    fn new(server: ForeignServer) -> ExpResult<Self> {
        let base_url = require_option("base_url", &server.options)?.to_string();
        let mapping = user_mapping_options(server.server_oid);
        let token = mapping
            .get("token")
            .or_else(|| server.options.get("token"))
            .cloned();
        let page_size = server
            .options
            .get("page_size")
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|v| *v > 0)
            .unwrap_or(DEFAULT_PAGE_SIZE);
        let timeout = server
            .options
            .get("timeout")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(DEFAULT_TIMEOUT);
        Ok(ExponentialFdw {
            client: Client::new(&base_url, token, timeout),
            lang: server.options.get("lang").cloned(),
            page_size,
            source: None,
            scan_lang: None,
            first_page: page_size,
            columns: Vec::new(),
            echo_subtree: None,
            echo_depth: None,
            echo_q: None,
            echo_path: None,
            modified_after: None,
            buffer: VecDeque::new(),
            cursor: None,
            started: false,
            done: false,
        })
    }

    fn get_rel_size(
        quals: &[Qual],
        _columns: &[Column],
        _sorts: &[Sort],
        limit: &Option<Limit>,
        _options: &HashMap<String, String>,
    ) -> ExpResult<(i64, i32)> {
        let p = collect_quals(quals);
        let keys = p.ids.len() + p.remote_ids.len() + p.location_ids.len() + p.paths.len();
        let rows = if keys > 0 {
            keys as i64
        } else if let Some(l) = limit {
            l.count + l.offset
        } else {
            1000
        };
        Ok((rows.max(1), 2048))
    }

    fn begin_scan(
        &mut self,
        quals: &[Qual],
        columns: &[Column],
        _sorts: &[Sort],
        limit: &Option<Limit>,
        options: &HashMap<String, String>,
    ) -> ExpResult<()> {
        if let Some(c) = columns.iter().find(|c| unsupported_column(c)) {
            return Err(ExpFdwError::Query(format!(
                "column {} has a type the wrapper cannot fill (use text, bigint, integer, smallint, double precision, real, boolean, timestamptz, timestamp, jsonb, text[] or bigint[])",
                c.name
            )));
        }
        let t = TableOptions::from_map(options)?;
        let p = collect_quals(quals);
        let source = plan(&t, &p)?;

        self.echo_subtree = None;
        self.echo_depth = None;
        if let Source::Children {
            location, depth, ..
        } = &source
            && (p.parent.is_none() || p.subtree.is_some())
        {
            self.echo_subtree = Some(*location);
            self.echo_depth = Some(*depth);
        }
        if let Source::Search { subtree, .. } = &source {
            self.echo_subtree = *subtree;
        }
        self.echo_q = p.q.clone();
        self.echo_path = if p.paths.len() == 1 {
            p.paths.first().cloned()
        } else {
            None
        };
        self.scan_lang = p.language.clone().or(t.lang.clone());
        self.modified_after = p.modified_after;
        // LIMIT only sizes the first page: the next pages are fetched when PostgreSQL asks for more rows, so a
        // LIMIT under a join or a local filter still returns every row it needs
        self.first_page = match limit {
            Some(l) => (l.count + l.offset).clamp(1, self.page_size),
            None => self.page_size,
        };
        self.columns = columns.to_vec();
        self.source = Some(source);
        self.buffer.clear();
        self.cursor = None;
        self.started = false;
        self.done = false;
        Ok(())
    }

    fn iter_scan(&mut self, row: &mut Row) -> ExpResult<Option<()>> {
        loop {
            if let Some(item) = self.buffer.pop_front() {
                if let Some((bound, exclusive)) = self.modified_after {
                    let m = item
                        .get("modified")
                        .and_then(Value::as_str)
                        .and_then(parse_time_micros);
                    let newest_first = matches!(
                        self.source,
                        Some(Source::Children {
                            newest_first: true,
                            ..
                        })
                    );
                    let older = match m {
                        Some(m) => {
                            if exclusive {
                                m <= bound
                            } else {
                                m < bound
                            }
                        }
                        None => false,
                    };
                    if older && newest_first {
                        // sorted newest first: everything after this one is older still
                        self.buffer.clear();
                        self.done = true;
                        return Ok(None);
                    }
                }
                self.fill_row(&item, row);
                return Ok(Some(()));
            }
            if self.done {
                return Ok(None);
            }
            check_for_interrupts!();
            self.fetch_next()?;
        }
    }

    fn re_scan(&mut self) -> ExpResult<()> {
        self.buffer.clear();
        self.cursor = None;
        self.started = false;
        self.done = false;
        Ok(())
    }

    fn end_scan(&mut self) -> ExpResult<()> {
        self.buffer.clear();
        self.source = None;
        Ok(())
    }

    fn import_foreign_schema(&mut self, stmt: ImportForeignSchemaStmt) -> ExpResult<Vec<String>> {
        let generic = stmt.remote_schema.eq_ignore_ascii_case("generic");
        let classes = if generic {
            None
        } else {
            match self.client.get("/classes", &[]) {
                Ok(v) => Some(schema::parse_classes(&v)),
                Err(ApiError::Status { status, .. }) if status == 401 || status == 403 => None,
                Err(e) => return Err(e.into()),
            }
        };
        let listed = |name: &str| stmt.table_list.iter().any(|t| t == name);
        // a table is named by its table name or by its class identifier
        let wanted2 = |a: &str, b: &str| -> bool {
            match stmt.list_type {
                ImportSchemaType::FdwImportSchemaAll => true,
                ImportSchemaType::FdwImportSchemaLimitTo => listed(a) || listed(b),
                ImportSchemaType::FdwImportSchemaExcept => !(listed(a) || listed(b)),
            }
        };
        let wanted = |a: &str| wanted2(a, a);
        let server = &stmt.server_name;
        let schema_name = &stmt.local_schema;
        let mut out = Vec::new();
        match classes {
            Some(list) => {
                for class in &list {
                    let table = schema::table_name(&class.identifier);
                    if wanted2(&table, &class.identifier) {
                        out.push(schema::class_table_ddl(schema_name, server, &table, class));
                    }
                }
            }
            None => {
                let limited = matches!(stmt.list_type, ImportSchemaType::FdwImportSchemaLimitTo);
                if limited && !generic {
                    // without the schema: one table per class named in LIMIT TO, with the fields as JSONB
                    for name in &stmt.table_list {
                        if schema::GENERIC_TABLES
                            .iter()
                            .any(|(t, _)| *t == name.as_str())
                        {
                            continue;
                        }
                        out.push(schema::generic_class_table_ddl(schema_name, server, name));
                    }
                }
                for (table, kind) in schema::GENERIC_TABLES {
                    if wanted(table) {
                        out.push(schema::generic_table_ddl(schema_name, server, table, kind));
                    }
                }
                if !generic && !self.client.has_token() {
                    report_notice(
                        "exponential_fdw: the content classes are readable for signed-in requests only; give the user mapping a token for one typed table per class",
                    );
                }
            }
        }
        Ok(out)
    }

    fn validator(options: Vec<Option<String>>, catalog: Option<pg_sys::Oid>) -> ExpResult<()> {
        let Some(catalog) = catalog else {
            return Ok(());
        };
        let allowed: &[&str] = if catalog == pg_sys::ForeignServerRelationId {
            check_options_contain(&options, "base_url")?;
            &["base_url", "lang", "page_size", "timeout", "token"]
        } else if catalog == pg_sys::UserMappingRelationId {
            &["token"]
        } else if catalog == pg_sys::ForeignTableRelationId {
            &["kind", "class", "root_location_id", "max_depth", "lang"]
        } else {
            return Ok(());
        };
        for opt in options.iter().flatten() {
            let name = opt.split_once('=').map(|(k, _)| k).unwrap_or(opt);
            if !allowed.contains(&name) {
                return Err(ExpFdwError::Query(format!(
                    "unknown option {name}; valid here: {}",
                    allowed.join(", ")
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(kind: &str) -> TableOptions {
        TableOptions {
            kind: kind.into(),
            class: None,
            root: 2,
            max_depth: None,
            lang: None,
        }
    }

    #[test]
    fn locations_default_to_children_of_the_root() {
        let s = plan(&opts("locations"), &Pushed::default()).ok().unwrap();
        assert_eq!(
            s,
            Source::Children {
                location: 2,
                depth: 1,
                classes: None,
                newest_first: false
            }
        );
    }

    #[test]
    fn subtree_and_depth_and_classes() {
        let p = Pushed {
            subtree: Some(97),
            max_depth: Some(3),
            classes: vec!["ng_article".into(), "ng_news".into()],
            ..Default::default()
        };
        let s = plan(&opts("locations"), &p).ok().unwrap();
        assert_eq!(
            s,
            Source::Children {
                location: 97,
                depth: 3,
                classes: Some("ng_article,ng_news".into()),
                newest_first: false
            }
        );
    }

    #[test]
    fn parent_is_one_level() {
        let p = Pushed {
            parent: Some(97),
            max_depth: Some(5),
            ..Default::default()
        };
        match plan(&opts("locations"), &p).ok().unwrap() {
            Source::Children {
                location, depth, ..
            } => assert_eq!((location, depth), (97, 1)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn ids_win() {
        let p = Pushed {
            ids: vec![1, 2],
            parent: Some(5),
            ..Default::default()
        };
        assert_eq!(
            plan(&opts("search"), &p).ok().unwrap(),
            Source::Single(vec!["/content/1".into(), "/content/2".into()], vec![])
        );
    }

    #[test]
    fn search_needs_q() {
        assert!(plan(&opts("search"), &Pushed::default()).is_err());
        let p = Pushed {
            q: Some("healthy".into()),
            subtree: Some(97),
            ..Default::default()
        };
        assert_eq!(
            plan(&opts("search"), &p).ok().unwrap(),
            Source::Search {
                q: "healthy".into(),
                classes: None,
                subtree: Some(97)
            }
        );
    }

    #[test]
    fn class_tables_go_deep_and_filter() {
        let mut t = opts("class");
        t.class = Some("ng_article".into());
        match plan(&t, &Pushed::default()).ok().unwrap() {
            Source::Children { depth, classes, .. } => {
                assert_eq!(depth, 10);
                assert_eq!(classes.as_deref(), Some("ng_article"));
            }
            other => panic!("{other:?}"),
        }
        let p = Pushed {
            classes: vec!["folder".into()],
            ..Default::default()
        };
        assert_eq!(plan(&t, &p).ok().unwrap(), Source::Single(vec![], vec![]));
    }

    #[test]
    fn modified_sorts_newest_first() {
        let p = Pushed {
            modified_after: Some((0, false)),
            ..Default::default()
        };
        match plan(&opts("locations"), &p).ok().unwrap() {
            Source::Children { newest_first, .. } => assert!(newest_first),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn depth_is_bounded() {
        let p = Pushed {
            subtree: Some(2),
            max_depth: Some(11),
            ..Default::default()
        };
        assert!(plan(&opts("locations"), &p).is_err());
    }
}
