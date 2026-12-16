//! exponential_fdw: the content REST API of Exponential CMS (`/api/content/v1`) as PostgreSQL foreign tables.

use pgrx::prelude::*;

::pgrx::pg_module_magic!(name, version);

pub mod api;
mod fdw;
pub mod schema;

extension_sql!(
    r#"
CREATE FOREIGN DATA WRAPPER exponential_fdw
  HANDLER exponential_fdw_handler
  VALIDATOR exponential_fdw_validator;
COMMENT ON FOREIGN DATA WRAPPER exponential_fdw IS 'The content REST API of Exponential CMS';
"#,
    name = "create_fdw",
    finalize
);

#[cfg(any(test, feature = "pg_test"))]
#[pg_schema]
mod tests {
    use pgrx::prelude::*;

    /// The mock server the CI starts (tests/mock/server.py).
    fn mock_url() -> String {
        std::env::var("EXP_MOCK_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8787/api/content/v1".into())
    }

    fn setup(token: Option<&str>) {
        Spi::run(&format!(
            "DROP SERVER IF EXISTS mock CASCADE; CREATE SERVER mock FOREIGN DATA WRAPPER exponential_fdw OPTIONS (base_url '{}', page_size '2');",
            mock_url()
        ))
        .unwrap();
        if let Some(t) = token {
            Spi::run(&format!(
                "CREATE USER MAPPING FOR CURRENT_USER SERVER mock OPTIONS (token '{t}');"
            ))
            .unwrap();
        }
        Spi::run("DROP SCHEMA IF EXISTS exp CASCADE; CREATE SCHEMA exp;").unwrap();
        Spi::run("IMPORT FOREIGN SCHEMA generic FROM SERVER mock INTO exp;").unwrap();
    }

    fn count(sql: &str) -> i64 {
        Spi::get_one::<i64>(sql).unwrap().unwrap()
    }

    #[pg_test]
    fn children_page_through_every_cursor() {
        setup(None);
        // 5 children of location 2, two per page: three requests
        assert_eq!(
            count("SELECT count(*) FROM exp.exp_locations WHERE parent_location_id = 2"),
            5
        );
        assert_eq!(
            Spi::get_one::<String>(
                "SELECT string_agg(name, ',' ORDER BY id) FROM exp.exp_locations WHERE parent_location_id = 2"
            )
            .unwrap()
            .unwrap(),
            "Home,News,Products,About,Contact"
        );
    }

    #[pg_test]
    fn subtree_depth_and_class_are_pushed_down() {
        setup(None);
        assert_eq!(
            count(
                "SELECT count(*) FROM exp.exp_locations WHERE subtree_of = 2 AND max_depth = 2 AND class_identifier = 'article'"
            ),
            3
        );
        assert_eq!(
            count(
                "SELECT count(*) FROM exp.exp_locations WHERE subtree_of = 2 AND max_depth = 2 AND class_identifier IN ('article', 'folder')"
            ),
            5
        );
    }

    #[pg_test]
    fn typed_columns() {
        setup(None);
        assert_eq!(
            Spi::get_one::<String>(
                "SELECT to_char(modified AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI') FROM exp.exp_content WHERE id = 11"
            )
            .unwrap()
            .unwrap(),
            "2026-03-02 10:00"
        );
        assert_eq!(
            Spi::get_one::<String>("SELECT fields->>'title' FROM exp.exp_content WHERE id = 11")
                .unwrap()
                .unwrap(),
            "First story"
        );
        assert!(
            !Spi::get_one::<bool>("SELECT hidden FROM exp.exp_content WHERE id = 11")
                .unwrap()
                .unwrap()
        );
    }

    #[pg_test]
    fn keys_that_do_not_exist_are_no_rows() {
        setup(None);
        assert_eq!(
            count("SELECT count(*) FROM exp.exp_content WHERE id IN (11, 999999)"),
            1
        );
        assert_eq!(
            count("SELECT count(*) FROM exp.exp_content WHERE remote_id = 'story-2'"),
            1
        );
        assert_eq!(
            count("SELECT count(*) FROM exp.exp_content WHERE location_id = 112"),
            1
        );
        assert_eq!(
            count("SELECT count(*) FROM exp.exp_content WHERE path = '/'"),
            1
        );
    }

    #[pg_test]
    fn search() {
        setup(None);
        assert_eq!(
            count("SELECT count(*) FROM exp.exp_search WHERE q = 'story'"),
            3
        );
        assert_eq!(
            Spi::get_one::<String>("SELECT q FROM exp.exp_search WHERE q = 'story' LIMIT 1")
                .unwrap()
                .unwrap(),
            "story"
        );
    }

    #[pg_test]
    fn modified_since_stops_paging() {
        setup(None);
        assert_eq!(
            count(
                "SELECT count(*) FROM exp.exp_locations WHERE subtree_of = 2 AND max_depth = 2 AND modified >= '2026-03-02T00:00:00Z'"
            ),
            2
        );
    }

    #[pg_test]
    fn limit_still_returns_enough_rows_under_a_local_filter() {
        setup(None);
        assert_eq!(
            count(
                "SELECT count(*) FROM (SELECT id FROM exp.exp_locations WHERE subtree_of = 2 AND max_depth = 2 AND name LIKE '%story%' LIMIT 3) s"
            ),
            3
        );
    }

    #[pg_test(error = "exponential_fdw: a search table needs WHERE q = '<words>'")]
    fn search_without_q_is_an_error() {
        setup(None);
        count("SELECT count(*) FROM exp.exp_search");
    }

    #[pg_test]
    fn import_without_token_gives_generic_tables() {
        setup(None);
        Spi::run("CREATE SCHEMA anon; IMPORT FOREIGN SCHEMA classes FROM SERVER mock INTO anon;")
            .unwrap();
        assert_eq!(
            count(
                "SELECT count(*) FROM information_schema.foreign_tables WHERE foreign_table_schema = 'anon'"
            ),
            3
        );
        Spi::run("CREATE SCHEMA anon2; IMPORT FOREIGN SCHEMA classes LIMIT TO (article) FROM SERVER mock INTO anon2;")
            .unwrap();
        assert_eq!(count("SELECT count(*) FROM anon2.article"), 3);
    }

    #[pg_test]
    fn import_with_token_gives_one_typed_table_per_class() {
        setup(Some("expk_test"));
        Spi::run("CREATE SCHEMA typed; IMPORT FOREIGN SCHEMA classes EXCEPT (folder) FROM SERVER mock INTO typed;")
            .unwrap();
        assert_eq!(
            Spi::get_one::<String>(
                "SELECT data_type FROM information_schema.columns WHERE table_schema = 'typed' AND table_name = 'article' AND column_name = 'rating'"
            )
            .unwrap()
            .unwrap(),
            "bigint"
        );
        assert_eq!(
            count(
                "SELECT count(*) FROM information_schema.tables WHERE table_schema = 'typed' AND table_name = 'folder'"
            ),
            0
        );
        assert_eq!(count("SELECT sum(rating)::bigint FROM typed.article"), 12);
        assert_eq!(
            Spi::get_one::<String>("SELECT title FROM typed.article WHERE id = 11")
                .unwrap()
                .unwrap(),
            "First story"
        );
    }

    #[pg_test(error = "exponential_fdw: unknown option nope; valid here: token")]
    fn validator_rejects_unknown_options() {
        setup(None);
        Spi::run("CREATE USER MAPPING FOR CURRENT_USER SERVER mock OPTIONS (nope 'x');").unwrap();
    }
}

/// This module is required by `cargo pgrx test` invocations.
#[cfg(test)]
pub mod pg_test {
    pub fn setup(_options: Vec<&str>) {}

    #[must_use]
    pub fn postgresql_conf_options() -> Vec<&'static str> {
        vec![]
    }
}
