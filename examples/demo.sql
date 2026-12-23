-- SPDX-License-Identifier: MIT OR LGPL-2.1-or-later OR GPL-2.0-or-later
-- exponential_fdw against the public demo site, anonymous and read-only. About ten requests in all.
\pset pager off
\set ECHO queries

CREATE EXTENSION exponential_fdw;

CREATE SERVER demo FOREIGN DATA WRAPPER exponential_fdw
  OPTIONS (base_url 'https://demo.exponential.earth/api/content/v1', page_size '50');

-- The three generic tables, whether or not the site lets anonymous requests read the classes.
CREATE SCHEMA exp;
IMPORT FOREIGN SCHEMA generic FROM SERVER demo INTO exp;
SELECT foreign_table_name FROM information_schema.foreign_tables WHERE foreign_table_schema = 'exp' ORDER BY 1;

-- The children of the root location (one request).
SELECT id, location_id, class_identifier, name, modified
  FROM exp.exp_locations WHERE parent_location_id = 2 ORDER BY location_id;

-- Three levels of the "Fit & Healthy" site by class (subtree and depth pushed down, paged by nextCursor).
SELECT class_identifier, count(*)
  FROM exp.exp_locations WHERE subtree_of = 97 AND max_depth = 3
 GROUP BY 1 ORDER BY 2 DESC, 1 LIMIT 8;

-- Articles and news only, newest first: the class filter is pushed down.
SELECT id, class_identifier, name, published::date
  FROM exp.exp_locations
 WHERE subtree_of = 97 AND max_depth = 3 AND class_identifier IN ('ng_article', 'ng_news')
 ORDER BY published DESC LIMIT 5;

-- Changed since a date: sorted by MODIFIED on the server, paging stops at the first older item.
SELECT id, name, modified
  FROM exp.exp_locations WHERE subtree_of = 97 AND max_depth = 3 AND modified >= '2026-01-01'
 ORDER BY modified DESC;

-- Search with the search engine of the site; LIMIT sizes the first page.
SELECT id, class_identifier, name FROM exp.exp_search WHERE q = 'healthy' LIMIT 5;

-- By URL alias and by id.
SELECT id, name, url FROM exp.exp_content WHERE path = '/';
SELECT id, name, fields->'metadata'->>'change' AS sitemap_change FROM exp.exp_content WHERE id = 95;

-- One table for a class named in LIMIT TO (typed when the site lets the classes be read, else its fields as JSONB;
-- the fields column is there in both).
IMPORT FOREIGN SCHEMA classes LIMIT TO (ng_article) FROM SERVER demo INTO exp;
SELECT id, name, left(fields->'full_intro'->>'text', 60) AS intro
  FROM exp.ng_article WHERE fields->'full_intro'->>'text' <> '' ORDER BY id LIMIT 3;

-- What is pushed down.
EXPLAIN (VERBOSE, COSTS OFF)
SELECT name FROM exp.exp_locations WHERE subtree_of = 97 AND max_depth = 2 AND class_identifier = 'ng_article' LIMIT 3;
