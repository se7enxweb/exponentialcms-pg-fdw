//! Columns, the mapping of content items onto them, and the DDL that IMPORT FOREIGN SCHEMA writes.

use serde_json::Value;

/// The values of the table option `kind`.
pub const TABLE_KINDS: &[&str] = &["locations", "content", "search", "class"];

/// The tables IMPORT FOREIGN SCHEMA creates when the content classes cannot be read, and their kinds.
pub const GENERIC_TABLES: [(&str, &str); 3] = [
    ("exp_locations", "locations"),
    ("exp_content", "content"),
    ("exp_search", "search"),
];

/// The columns every table has: (name, type).
pub const COMMON_COLUMNS: &[(&str, &str)] = &[
    ("id", "bigint"),
    ("remote_id", "text"),
    ("class_identifier", "text"),
    ("class_name", "text"),
    ("name", "text"),
    ("language", "text"),
    ("languages", "text[]"),
    ("main_language", "text"),
    ("published", "timestamptz"),
    ("modified", "timestamptz"),
    ("owner_id", "bigint"),
    ("section_id", "bigint"),
    ("main_location_id", "bigint"),
    ("location_id", "bigint"),
    ("parent_location_id", "bigint"),
    ("depth", "integer"),
    ("path_string", "text"),
    ("priority", "integer"),
    ("hidden", "boolean"),
    ("invisible", "boolean"),
    ("url", "text"),
    ("url_alias", "text"),
    ("href", "text"),
];

/// Query columns: they take a value from the WHERE clause and give it back on every row.
pub const QUERY_COLUMNS: &[(&str, &str)] = &[
    ("subtree_of", "bigint"),
    ("max_depth", "integer"),
    ("q", "text"),
    ("path", "text"),
];

/// The value of a column for one content item of the API.
pub fn value_for_column<'a>(item: &'a Value, column: &str) -> Option<&'a Value> {
    let loc = || item.get("location");
    match column {
        "id" => item.get("id"),
        "remote_id" => item.get("remoteId"),
        "class_identifier" => item.get("classIdentifier"),
        "class_name" => item.get("className"),
        "name" => item.get("name"),
        "language" => item.get("language"),
        "languages" => item.get("languages"),
        "main_language" => item.get("mainLanguage"),
        "published" => item.get("published"),
        "modified" => item.get("modified"),
        "owner_id" => item.get("ownerId"),
        "section_id" => item.get("sectionId"),
        "main_location_id" => item.get("mainLocationId"),
        "location_id" => loc()?.get("id"),
        "parent_location_id" => loc()?.get("parentId"),
        "depth" => loc()?.get("depth"),
        "path_string" => loc()?.get("pathString"),
        "priority" => loc()?.get("priority"),
        "hidden" => loc()?.get("hidden"),
        "invisible" => loc()?.get("invisible"),
        "url" => item.get("url"),
        "url_alias" => loc()?.get("urlAlias"),
        "href" => item.get("href"),
        "fields" => item.get("fields"),
        "raw" => Some(item),
        other => {
            let fields = item.get("fields")?;
            fields
                .get(other)
                .or_else(|| other.strip_prefix("field_").and_then(|f| fields.get(f)))
        }
    }
}

/// A content class and its fields, as `/classes` lists them.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassInfo {
    pub identifier: String,
    pub name: String,
    pub fields: Vec<(String, String)>,
}

pub fn parse_classes(v: &Value) -> Vec<ClassInfo> {
    let items = v
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    items
        .iter()
        .filter_map(|c| {
            let identifier = c.get("identifier")?.as_str()?.to_string();
            let name = c
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&identifier)
                .to_string();
            let fields = c
                .get("fields")
                .and_then(Value::as_array)
                .map(|fs| {
                    fs.iter()
                        .filter_map(|f| {
                            Some((
                                f.get("identifier")?.as_str()?.to_string(),
                                f.get("datatype")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(ClassInfo {
                identifier,
                name,
                fields,
            })
        })
        .collect()
}

/// The PostgreSQL type of a field of the given datatype.
pub fn column_type(datatype: &str) -> &'static str {
    match datatype {
        "ezstring" | "eztext" => "text",
        "ezinteger" => "bigint",
        "ezfloat" => "double precision",
        "ezboolean" => "boolean",
        "ezdate" | "ezdatetime" => "timestamptz",
        _ => "jsonb",
    }
}

/// A table or column name from an identifier: lower case, letters, digits and underscores.
pub fn table_name(identifier: &str) -> String {
    let mut s: String = identifier
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()) {
        s.insert(0, '_');
    }
    s
}

pub fn quote_ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

pub fn quote_literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn base_columns() -> Vec<String> {
    COMMON_COLUMNS
        .iter()
        .chain(QUERY_COLUMNS.iter())
        .map(|(n, t)| format!("{} {}", quote_ident(n), t))
        .collect()
}

fn ddl(
    schema: &str,
    server: &str,
    table: &str,
    columns: Vec<String>,
    options: &[(&str, &str)],
) -> String {
    let opts: Vec<String> = options
        .iter()
        .map(|(k, v)| format!("{k} {}", quote_literal(v)))
        .collect();
    format!(
        "CREATE FOREIGN TABLE {}.{} (\n  {}\n) SERVER {} OPTIONS ({})",
        quote_ident(schema),
        quote_ident(table),
        columns.join(",\n  "),
        quote_ident(server),
        opts.join(", ")
    )
}

/// One of the three generic tables.
pub fn generic_table_ddl(schema: &str, server: &str, table: &str, kind: &str) -> String {
    let mut cols = base_columns();
    cols.push("\"fields\" jsonb".into());
    cols.push("\"raw\" jsonb".into());
    ddl(schema, server, table, cols, &[("kind", kind)])
}

/// A table for one class whose fields are not known: the fields as one JSONB column.
pub fn generic_class_table_ddl(schema: &str, server: &str, class: &str) -> String {
    let mut cols = base_columns();
    cols.push("\"fields\" jsonb".into());
    cols.push("\"raw\" jsonb".into());
    ddl(
        schema,
        server,
        &table_name(class),
        cols,
        &[("kind", "class"), ("class", class)],
    )
}

/// A table for one class with one typed column per field.
pub fn class_table_ddl(schema: &str, server: &str, table: &str, class: &ClassInfo) -> String {
    let mut cols = base_columns();
    let taken: Vec<&str> = COMMON_COLUMNS
        .iter()
        .chain(QUERY_COLUMNS.iter())
        .map(|(n, _)| *n)
        .chain(["fields", "raw"])
        .collect();
    for (field, datatype) in &class.fields {
        let mut col = table_name(field);
        if taken.contains(&col.as_str()) || col != *field {
            // a field named like a common column, or not a plain name: read it as field_<identifier>
            col = format!("field_{field}");
        }
        cols.push(format!("{} {}", quote_ident(&col), column_type(datatype)));
    }
    cols.push("\"fields\" jsonb".into());
    cols.push("\"raw\" jsonb".into());
    ddl(
        schema,
        server,
        table,
        cols,
        &[("kind", "class"), ("class", &class.identifier)],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item() -> Value {
        serde_json::from_str(
            r#"{"id":79,"remoteId":"r-79","classIdentifier":"ng_frontpage","className":"Frontpage","name":"Bold",
            "language":"eng-US","languages":["eng-US"],"mainLanguage":"eng-US","published":"2022-10-19T02:14:25-07:00",
            "modified":"2022-11-30T04:41:49-08:00","ownerId":14,"sectionId":1,"mainLocationId":81,"url":"https://x/bold",
            "location":{"id":81,"remoteId":"n-81","parentId":2,"contentId":79,"depth":2,"pathString":"/1/2/81/","priority":0,
            "hidden":false,"invisible":false,"urlAlias":"bold","href":"h","childrenHref":"c"},"href":"https://x/api/content/v1/content/79",
            "fields":{"title":"Bold","name":"field called name"}}"#,
        )
        .unwrap()
    }

    #[test]
    fn maps_common_columns() {
        let i = item();
        assert_eq!(value_for_column(&i, "id"), Some(&Value::from(79)));
        assert_eq!(
            value_for_column(&i, "parent_location_id"),
            Some(&Value::from(2))
        );
        assert_eq!(
            value_for_column(&i, "url_alias"),
            Some(&Value::from("bold"))
        );
        assert_eq!(value_for_column(&i, "title"), Some(&Value::from("Bold")));
        assert_eq!(value_for_column(&i, "name"), Some(&Value::from("Bold")));
        assert_eq!(
            value_for_column(&i, "field_name"),
            Some(&Value::from("field called name"))
        );
        assert_eq!(value_for_column(&i, "nope"), None);
    }

    #[test]
    fn maps_datatypes() {
        assert_eq!(column_type("ezstring"), "text");
        assert_eq!(column_type("ezinteger"), "bigint");
        assert_eq!(column_type("ezdatetime"), "timestamptz");
        assert_eq!(column_type("ezimage"), "jsonb");
    }

    #[test]
    fn writes_class_ddl() {
        let c = ClassInfo {
            identifier: "ng_article".into(),
            name: "Article".into(),
            fields: vec![
                ("title".into(), "ezstring".into()),
                ("name".into(), "ezstring".into()),
                ("rating".into(), "ezinteger".into()),
            ],
        };
        let d = class_table_ddl("public", "demo", "ng_article", &c);
        assert!(d.starts_with("CREATE FOREIGN TABLE \"public\".\"ng_article\" ("));
        assert!(d.contains("\"title\" text"));
        assert!(d.contains("\"field_name\" text"));
        assert!(d.contains("\"rating\" bigint"));
        assert!(d.ends_with("SERVER \"demo\" OPTIONS (kind 'class', class 'ng_article')"));
    }

    #[test]
    fn names_tables() {
        assert_eq!(table_name("ng_article"), "ng_article");
        assert_eq!(table_name("My-Class"), "my_class");
        assert_eq!(table_name("1x"), "_1x");
    }

    #[test]
    fn parses_classes() {
        let v: Value = serde_json::from_str(
            r#"{"items":[{"identifier":"folder","name":"Folder","fields":[{"identifier":"name","datatype":"ezstring"}]}],"schemaHash":"x"}"#,
        )
        .unwrap();
        let c = parse_classes(&v);
        assert_eq!(c.len(), 1);
        assert_eq!(
            c[0].fields,
            vec![("name".to_string(), "ezstring".to_string())]
        );
    }
}
