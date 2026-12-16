#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR LGPL-2.1-or-later OR GPL-2.0-or-later
"""A mock of the content REST API of Exponential (/api/content/v1) for the tests of exponential_fdw.

Python standard library only. The answers have the shape of a real site: pages with nextCursor and links,
problem documents (RFC 9457) for errors, /classes readable for signed-in requests only (Bearer expk_test).

    python3 tests/mock/server.py [port]     # default 8787, or EXP_MOCK_PORT
"""

import base64
import json
import os
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, unquote, urlparse

PREFIX = "/api/content/v1"
TOKEN = "expk_test"
BASE = "http://127.0.0.1"

# (content id, location id, parent location id, class, name, modified, extra fields)
NODES = [
    (1, 2, 1, "folder", "Root", "2025-01-01T00:00:00+00:00", {}),
    (10, 12, 2, "folder", "Home", "2025-02-01T00:00:00+00:00", {}),
    (20, 22, 2, "folder", "News", "2025-02-02T00:00:00+00:00", {}),
    (30, 32, 2, "page", "Products", "2025-02-03T00:00:00+00:00", {}),
    (40, 42, 2, "page", "About", "2025-02-04T00:00:00+00:00", {}),
    (50, 52, 2, "page", "Contact", "2025-02-05T00:00:00+00:00", {}),
    (11, 111, 22, "article", "First story", "2026-03-02T02:00:00-08:00", {"rating": 3}),
    (12, 112, 22, "article", "Second story", "2026-03-05T09:30:00+01:00", {"rating": 4}),
    (13, 113, 22, "article", "Third story", "2026-01-10T12:00:00+00:00", {"rating": 5}),
]

CLASSES = {
    "folder": ("Folder", [("name", "ezstring"), ("short_description", "ezrichtext")]),
    "page": ("Page", [("title", "ezstring"), ("body", "ezrichtext"), ("show_children", "ezboolean")]),
    "article": (
        "Article",
        [("title", "ezstring"), ("intro", "ezrichtext"), ("rating", "ezinteger"), ("publish_date", "ezdatetime")],
    ),
}

BY_LOCATION = {n[1]: n for n in NODES}
BY_CONTENT = {n[0]: n for n in NODES}


def path_of(loc_id):
    parts = []
    while loc_id in BY_LOCATION and loc_id != 1:
        parts.append(loc_id)
        loc_id = BY_LOCATION[loc_id][2]
    return "/1/" + "".join(f"{p}/" for p in reversed(parts))


def alias_of(node):
    if node[1] == 12:
        return ""
    return node[4].lower().replace(" ", "-")


def item(node, lang="eng-GB"):
    cid, lid, parent, cls, name, modified, extra = node
    depth = path_of(lid).count("/") - 2
    alias = alias_of(node)
    fields = {"title": name, "name": name}
    if cls == "article":
        fields.update(
            {
                "intro": {"html": f"<p>{name}</p>", "text": name},
                "publish_date": modified,
            }
        )
    if cls == "page":
        fields.update({"body": {"html": "<p>Body</p>", "text": "Body"}, "show_children": True})
    fields.update(extra)
    return {
        "id": cid,
        "remoteId": f"story-{cid - 10}" if cls == "article" else f"remote-{cid}",
        "classIdentifier": cls,
        "className": CLASSES[cls][0],
        "name": name,
        "language": lang,
        "languages": ["eng-GB", "ger-DE"],
        "mainLanguage": "eng-GB",
        "published": "2025-01-01T00:00:00+00:00",
        "modified": modified,
        "ownerId": 14,
        "sectionId": 1,
        "mainLocationId": lid,
        "url": f"{BASE}/{alias}",
        "location": {
            "id": lid,
            "remoteId": f"node-{lid}",
            "parentId": parent,
            "contentId": cid,
            "depth": depth,
            "pathString": path_of(lid),
            "priority": 0,
            "hidden": False,
            "invisible": False,
            "urlAlias": alias,
            "href": f"{BASE}{PREFIX}/locations/{lid}",
            "childrenHref": f"{BASE}{PREFIX}/locations/{lid}/children",
        },
        "href": f"{BASE}{PREFIX}/content/{cid}",
        "fields": fields,
    }


def problem(status, code, detail):
    titles = {400: "Bad request", 401: "Unauthorized", 403: "Forbidden", 404: "Not found"}
    return status, {
        "type": f"urn:exponential:problem:{code}",
        "title": titles.get(status, "Error"),
        "status": status,
        "detail": detail,
        "code": code,
    }


def cursor_for(index):
    return base64.b64encode(f"exp:{index}".encode()).decode()


def page(nodes, query, path, lang):
    try:
        limit = int(query.get("limit", ["25"])[0])
    except ValueError:
        return problem(400, "bad_request", "limit is not a number")
    offset = int(query.get("offset", ["0"])[0])
    if "cursor" in query:
        decoded = base64.b64decode(query["cursor"][0]).decode()
        offset = int(decoded.split(":", 1)[1]) + 1
    chunk = nodes[offset : offset + limit]
    last = offset + len(chunk) - 1
    more = offset + limit < len(nodes)
    return 200, {
        "items": [item(n, lang) for n in chunk],
        "total": len(nodes),
        "limit": limit,
        "offset": offset,
        "nextCursor": cursor_for(last) if more and chunk else None,
        "links": {
            "self": f"{BASE}{path}?limit={limit}&offset={offset}",
            "next": f"{BASE}{path}?limit={limit}&offset={offset + limit}" if more else None,
            "prev": f"{BASE}{path}?limit={limit}&offset={max(0, offset - limit)}" if offset else None,
        },
    }


def below(loc_id, depth):
    base = path_of(loc_id)
    out = []
    for n in NODES:
        p = path_of(n[1])
        if p != base and p.startswith(base) and p.count("/") - base.count("/") <= depth:
            out.append(n)
    return out


def class_doc(identifier):
    name, fields = CLASSES[identifier]
    return {
        "identifier": identifier,
        "name": name,
        "description": None,
        "schema": identifier.title(),
        "graphqlType": identifier.title(),
        "container": identifier == "folder",
        "fields": [
            {
                "identifier": f,
                "name": f.replace("_", " ").title(),
                "description": None,
                "datatype": d,
                "required": False,
                "translatable": True,
                "searchable": True,
            }
            for f, d in fields
        ],
        "itemsHref": f"{BASE}{PREFIX}/search?class={identifier}",
    }


def route(path, query, headers):
    signed_in = headers.get("Authorization", "") == f"Bearer {TOKEN}"
    lang = query.get("lang", ["eng-GB"])[0]
    if not path.startswith(PREFIX):
        return problem(404, "not_found", "Not an API path.")
    rest = path[len(PREFIX) :]
    parts = [unquote(p) for p in rest.strip("/").split("/") if p]

    if parts == ["version"]:
        return 200, {
            "api": 1,
            "apiVersions": [1],
            "openapi": {"version": "3.1.0", "url": f"{BASE}/api/openapi.json", "hash": "mock"},
            "schemaHash": "mock",
            "graphql": {"enabled": False, "url": "", "sdlUrl": "", "schemaHash": None},
            "kernel": "6.0.15",
            "siteaccess": "site",
            "classes": len(CLASSES),
        }
    if parts and parts[0] == "classes":
        if not signed_in:
            return problem(
                403,
                "forbidden",
                "The schema is readable for signed-in requests only (rest.ini [ContentApiSettings] SchemaAccess).",
            )
        if len(parts) == 1:
            return 200, {"items": [class_doc(c) for c in CLASSES], "schemaHash": "mock"}
        if parts[1] in CLASSES:
            return 200, class_doc(parts[1])
        return problem(404, "not_found", "There is no such class.")
    if len(parts) == 2 and parts[0] == "content" and parts[1].isdigit():
        n = BY_CONTENT.get(int(parts[1]))
        return (200, item(n, lang)) if n else problem(404, "not_found", "There is no such content, or it may not be read.")
    if len(parts) == 3 and parts[:2] == ["content", "remote"]:
        for n in NODES:
            if item(n)["remoteId"] == parts[2]:
                return 200, item(n, lang)
        return problem(404, "not_found", "There is no such content, or it may not be read.")
    if len(parts) >= 2 and parts[0] == "locations" and parts[1].isdigit():
        loc = int(parts[1])
        if loc not in BY_LOCATION:
            return problem(404, "not_found", "There is no such location, or it may not be read.")
        if len(parts) == 2:
            return 200, item(BY_LOCATION[loc], lang)
        if parts[2:] == ["children"]:
            depth = int(query.get("depth", ["1"])[0])
            if not 1 <= depth <= 10:
                return problem(400, "bad_request", "depth must be between 1 and 10.")
            nodes = below(loc, depth)
            if "class" in query:
                wanted = query["class"][0].split(",")
                nodes = [n for n in nodes if n[3] in wanted]
            sort = query.get("sort", ["PATH"])[0]
            if sort == "MODIFIED":
                from datetime import datetime

                nodes.sort(key=lambda n: datetime.fromisoformat(n[5]), reverse=query.get("order", ["ASC"])[0] == "DESC")
            else:
                nodes.sort(key=lambda n: path_of(n[1]))
            return page(nodes, query, path, lang)
    if parts == ["search"]:
        if "q" not in query:
            return problem(400, "bad_request", "q is required.")
        words = query["q"][0].lower()
        nodes = [n for n in NODES if words in n[4].lower()]
        if "class" in query:
            wanted = query["class"][0].split(",")
            nodes = [n for n in nodes if n[3] in wanted]
        if "parentLocationId" in query:
            nodes = [n for n in nodes if n in below(int(query["parentLocationId"][0]), 10)]
        return page(nodes, query, path, lang)
    if parts == ["resolve"]:
        wanted = query.get("path", [""])[0].strip("/")
        for n in NODES:
            if n[1] != 2 and alias_of(n) == wanted:
                return 200, item(n, lang)
        return problem(404, "not_found", "There is no such content, or it may not be read.")
    return problem(404, "not_found", "Not an API path.")


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        url = urlparse(self.path)
        status, body = route(url.path, parse_qs(url.query), self.headers)
        data = json.dumps(body).encode()
        self.send_response(status)
        ctype = "application/json" if status < 400 else "application/problem+json"
        self.send_header("Content-Type", f"{ctype}; charset=UTF-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("X-Exponential-Schema", "mock")
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, fmt, *args):
        sys.stderr.write("mock: " + (fmt % args) + "\n")


def main():
    port = int(sys.argv[1]) if len(sys.argv) > 1 else int(os.environ.get("EXP_MOCK_PORT", "8787"))
    ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()


if __name__ == "__main__":
    main()
