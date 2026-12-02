#!/usr/bin/env python3
"""Project status: seed corpus replay, mutation fuzzing and end-to-end runs.

``project_status.py`` parses the ``workflow_run`` payload, whose head branch
and owner a contributor chooses, and GraphQL responses, and writes a project
item, so every parser is an untrusted-input boundary. Each corpus file is
named ``<kind>__<case>``; every corpus input and every mutation of one must
be refused with ``ClaInputError``, reported as a GraphQL error, or read
exactly as the oracle reads it. The oracle checks shapes field by field by
hand instead of using the module's patterns. The end-to-end tests drive
``main`` over a fake GitHub to check which status each pull request state
gets, that closed pull requests are left alone, that closing a
milestone archives exactly its finished items on the project, and that an
issue's labels set the Priority they imply.
"""

from __future__ import annotations

import contextlib
import copy
import datetime
import importlib.util
import io
import json
import random
import sys
import tempfile
import unittest
from pathlib import Path
from types import ModuleType
from typing import Callable

ROOT = Path(__file__).resolve().parents[2]
CORPUS = Path(__file__).resolve().parent / "project_status_corpus"


def _load(name: str, path: Path) -> ModuleType:
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise RuntimeError(path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


# The script imports these by name, as it does when the workflow runs it
# from scripts/.
cla = _load("cla_check", ROOT / "scripts" / "cla_check.py")
_load("maintainer_review", ROOT / "scripts" / "maintainer_review.py")
ps = _load("project_status", ROOT / "scripts" / "project_status.py")

SHA_A = "a" * 40
#: The date ``main`` writes as the Start date.
TODAY = datetime.datetime.now(datetime.timezone.utc).date().isoformat()
SHA_B = "b" * 40


class Refused(Exception):
    """The oracle refuses the input."""


class GraphQLError(Exception):
    """The oracle reads a GraphQL error response."""


# --- Oracle -----------------------------------------------------------------

ALNUM = set("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789")
HEX = set("0123456789abcdef")


def o_json(raw: bytes) -> object:
    """Decodes JSON, refusing oversize, non-UTF-8 and NaN/Infinity documents."""
    if len(raw) > 4 * 1024 * 1024:
        raise Refused
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        raise Refused

    def bad(_: str) -> object:
        raise Refused

    try:
        return json.loads(text, parse_constant=bad)
    except (ValueError, RecursionError):
        raise Refused


def o_obj(value: object) -> dict:
    if not isinstance(value, dict):
        raise Refused
    return value


def o_str(value: object) -> str:
    if not isinstance(value, str):
        raise Refused
    return value


def o_bool(value: object) -> bool:
    if value is not True and value is not False:
        raise Refused
    return value


def o_node(value: object) -> str:
    """A node id: 1 to 100 ASCII letters, digits, underscores, hyphens or equals signs."""
    text = o_str(value)
    if not 1 <= len(text) <= 100 or any(c not in ALNUM and c not in "_=-" for c in text):
        raise Refused
    return text


def o_isodate(text: str) -> bool:
    """Whether ``text`` is four digits, a hyphen, two digits, a hyphen and two digits."""
    digits = set("0123456789")
    return len(text) == 10 and text[4] == "-" and text[7] == "-" and all(c in digits for i, c in enumerate(text) if i not in (4, 7))


def o_label(value: object) -> str:
    """An option name or id: 1 to 100 printable characters."""
    text = o_str(value)
    if not 1 <= len(text) <= 100 or not text.isprintable():
        raise Refused
    return text


def o_data(doc: object) -> dict:
    obj = o_obj(doc)
    if "errors" in obj and obj["errors"] is not None:
        errors = obj["errors"]
        if not isinstance(errors, list) or len(errors) == 0:
            raise Refused
        raise GraphQLError
    return o_obj(obj.get("data"))


CURSOR_CHARS = ALNUM | set("+/=_:-")


def oracle(kind: str, raw: bytes) -> object:
    """Reads ``raw`` as a document of ``kind``, independently of the module."""
    doc = o_json(raw)
    if kind == "mlevent":
        payload = o_obj(doc)
        action = o_str(payload.get("action"))
        number = o_obj(payload.get("milestone")).get("number")
        if isinstance(number, bool) or not isinstance(number, int) or not 1 <= number <= 2**53 - 1:
            raise Refused
        return number if action == "closed" else None
    if kind == "issueevent":
        payload = o_obj(doc)
        action = o_str(payload.get("action"))
        number = o_obj(payload.get("issue")).get("number")
        if isinstance(number, bool) or not isinstance(number, int) or not 1 <= number <= 2**53 - 1:
            raise Refused
        return number if action in ("opened", "reopened", "labeled", "unlabeled", "assigned", "milestoned") else None
    if kind == "issue":
        issue = o_obj(doc)
        if issue.get("pull_request") is not None:
            raise Refused
        state = o_str(issue.get("state"))
        if state not in ("open", "closed"):
            raise Refused
        entries = issue.get("labels")
        if not isinstance(entries, list) or len(entries) > 100:
            raise Refused
        labels = set()
        for entry in entries:
            name = o_str(o_obj(entry).get("name"))
            if not 1 <= len(name) <= 50 or not name.isprintable():
                raise Refused
            labels.add(name)
        assignees = issue.get("assignees")
        if not isinstance(assignees, list):
            raise Refused
        due = None
        milestone = issue.get("milestone")
        if milestone is not None:
            due_on = o_obj(milestone).get("due_on")
            if due_on is not None:
                text = o_str(due_on)
                if len(text) > 40 or len(text) < 11 or text[10] != "T" or not o_isodate(text[:10]):
                    raise Refused
                due = text[:10]
        return (state, sorted(labels), len(assignees) > 0, due)
    if kind == "dates":
        if not isinstance(doc, list) or len(doc) > 100:
            raise Refused
        found = None
        for entry in doc:
            value = o_obj(entry)
            field = value.get("issue_field_id")
            if isinstance(field, bool) or not isinstance(field, int) or not 1 <= field <= 2**53 - 1:
                raise Refused
            if field == 78:
                found = value
        if found is None:
            return None
        if found.get("data_type") != "date":
            raise Refused
        if found.get("value") is None:
            return None
        text = o_str(found.get("value"))
        if not o_isodate(text):
            raise Refused
        return text
    if kind == "closing":
        data = o_data(doc)
        pull = o_obj(o_obj(data.get("repository")).get("pullRequest"))
        nodes = o_obj(pull.get("closingIssuesReferences")).get("nodes")
        if not isinstance(nodes, list) or len(nodes) > 20:
            raise Refused
        numbers = []
        for node in nodes:
            issue = o_obj(node)
            number = issue.get("number")
            if isinstance(number, bool) or not isinstance(number, int) or not 1 <= number <= 2**53 - 1:
                raise Refused
            if o_str(o_obj(issue.get("repository")).get("nameWithOwner")).lower() == "bookclerk/bookclerk":
                numbers.append(number)
        return numbers
    if kind == "fields":
        if not isinstance(doc, list) or len(doc) > 100:
            raise Refused
        found = None
        for entry in doc:
            value = o_obj(entry)
            field = value.get("issue_field_id")
            if isinstance(field, bool) or not isinstance(field, int) or not 1 <= field <= 2**53 - 1:
                raise Refused
            if field == 77:
                found = value
        if found is None:
            return None
        if found.get("data_type") != "single_select":
            raise Refused
        option = found.get("single_select_option")
        if option is None:
            return None
        return o_label(o_obj(option).get("name"))
    if kind == "event":
        run = o_obj(o_obj(doc).get("workflow_run"))
        if run.get("event") not in ("pull_request", "pull_request_review"):
            raise Refused
        repo = o_obj(run.get("head_repository"))
        owner = o_str(o_obj(repo.get("owner")).get("login"))
        if not (1 <= len(owner) <= 39 and owner[0] in ALNUM and all(c in ALNUM or c == "-" for c in owner)):
            raise Refused
        branch = o_str(run.get("head_branch"))
        if not 1 <= len(branch) <= 255 or not branch.isprintable():
            raise Refused
        sha = o_str(run.get("head_sha"))
        if len(sha) != 40 or any(c not in HEX for c in sha):
            raise Refused
        repo_id = repo.get("id")
        if isinstance(repo_id, bool) or not isinstance(repo_id, int) or not 1 <= repo_id <= 2**53 - 1:
            raise Refused
        return (sha, branch, repo_id, owner)
    data = o_data(doc)
    if kind == "pull":
        pull = o_obj(o_obj(data.get("repository")).get("pullRequest"))
        state = o_str(pull.get("state"))
        if state not in ("OPEN", "CLOSED", "MERGED"):
            raise Refused
        return (o_node(pull.get("id")), state, o_bool(pull.get("isDraft")), o_bool(pull.get("isInMergeQueue")))
    if kind == "project":
        project = o_obj(o_obj(data.get("organization")).get("projectV2"))
        field = o_obj(project.get("field"))
        if field.get("__typename") != "ProjectV2SingleSelectField":
            raise Refused
        entries = field.get("options")
        if not isinstance(entries, list) or len(entries) > 50:
            raise Refused
        options: dict[str, str] = {}
        for entry in entries:
            option = o_obj(entry)
            name = o_label(option.get("name"))
            if name in options:
                raise Refused
            options[name] = o_label(option.get("id"))
        return (o_node(project.get("id")), o_node(field.get("id")), options)
    if kind in ("mlissues", "mlprs"):
        milestone = o_obj(o_obj(data.get("repository")).get("milestone"))
        connection = o_obj(milestone.get("issues" if kind == "mlissues" else "pullRequests"))
        info = o_obj(connection.get("pageInfo"))
        cursor = None
        if o_bool(info.get("hasNextPage")):
            cursor = o_str(info.get("endCursor"))
            if not 1 <= len(cursor) <= 200 or any(c not in CURSOR_CHARS for c in cursor):
                raise Refused
        nodes = connection.get("nodes")
        if not isinstance(nodes, list) or len(nodes) > 50:
            raise Refused
        items = []
        for node in nodes:
            entries = o_obj(o_obj(node).get("projectItems")).get("nodes")
            if not isinstance(entries, list) or len(entries) > 20:
                raise Refused
            for entry in entries:
                item = o_obj(entry)
                item_id = o_node(item.get("id"))
                if o_node(o_obj(item.get("project")).get("id")) == "PVT_1":
                    items.append(item_id)
        return (items, cursor)
    if kind == "archived":
        return o_node(o_obj(o_obj(data.get("archiveProjectV2Item")).get("item")).get("id"))
    if kind == "added":
        return o_node(o_obj(o_obj(data.get("addProjectV2ItemById")).get("item")).get("id"))
    if kind == "set":
        return o_node(o_obj(o_obj(data.get("updateProjectV2ItemFieldValue")).get("projectV2Item")).get("id"))
    raise AssertionError(kind)


def module(kind: str, raw: bytes) -> object:
    """Reads ``raw`` with the module, shaped like the oracle's answer."""
    if kind == "event":
        h = ps.parse_event("workflow_run", raw)
        return (h.sha, h.branch, h.repo_id, h.owner)
    if kind == "pull":
        p = ps.parse_pull(raw)
        return (p.node_id, p.state.value, p.draft, p.queued)
    if kind == "issue":
        i = ps.parse_issue(raw)
        return (i.state.value, sorted(i.labels), i.assigned, i.due)
    if kind == "dates":
        return ps.parse_date_value(raw, 78)
    if kind == "closing":
        return ps.parse_closing_issues(raw, "bookclerk/bookclerk")
    if kind == "fields":
        return ps.parse_field_value(raw, 77)
    if kind == "issueevent":
        return ps.parse_issue_event(raw)
    if kind == "project":
        p = ps.parse_project(raw)
        return (p.node_id, p.field_id, p.options)
    if kind == "mlevent":
        return ps.parse_milestone_event(raw)
    if kind in ("mlissues", "mlprs"):
        which = ps.MilestoneList.ISSUES if kind == "mlissues" else ps.MilestoneList.PULL_REQUESTS
        page = ps.parse_milestone_page(raw, which, "PVT_1")
        return (page.items, page.next_cursor)
    if kind == "archived":
        return ps.parse_archived_item(raw)
    if kind == "added":
        return ps.parse_added_item(raw)
    if kind == "set":
        return ps.parse_set_status(raw)
    raise AssertionError(kind)


def outcome(kind: str, raw: bytes, reader: Callable[[str, bytes], object]) -> tuple:
    """Runs ``reader`` and folds a refusal or a GraphQL error into a marker."""
    try:
        return ("read", reader(kind, raw))
    except (Refused, cla.ClaInputError):
        return ("refused",)
    except (GraphQLError, cla.ApiError):
        return ("error",)


def corpus() -> list[tuple[str, str, bytes]]:
    cases = []
    for path in sorted(CORPUS.iterdir()):
        kind, _, case = path.name.partition("__")
        cases.append((kind, case, path.read_bytes()))
    return cases


def assert_matches(test: unittest.TestCase, kind: str, raw: bytes, label: str) -> None:
    test.assertEqual(outcome(kind, raw, module), outcome(kind, raw, oracle), label)


class CorpusTests(unittest.TestCase):
    """Replays the seed corpus against the oracle."""

    def test_corpus_matches_oracle(self) -> None:
        cases = corpus()
        self.assertGreaterEqual(len(cases), 20)
        for kind, case, raw in cases:
            assert_matches(self, kind, raw, f"{kind}__{case}")

    def test_expected_outcomes(self) -> None:
        expected = {
            "event__basic": "read",
            "event__push": "refused",
            "pull__open": "read",
            "pull__unknown_state": "refused",
            "pull__errors": "error",
            "pull__empty_errors": "refused",
            "project__basic": "read",
            "project__duplicate_option": "refused",
            "project__text_field": "refused",
            "set__errors": "error",
            "mlissues__basic": "read",
            "mlissues__bad_cursor": "refused",
            "mlprs__errors": "error",
            "mlevent__closed": "read",
            "mlevent__bad_number": "refused",
            "issue__open": "read",
            "issue__long_label": "refused",
            "issue__unknown_state": "refused",
            "issueevent__labeled": "read",
            "issueevent__bad_number": "refused",
            "issue__pull_request": "refused",
            "fields__high": "read",
            "fields__text_type": "refused",
            "issue__milestone_due": "read",
            "issue__bad_due": "refused",
            "dates__set": "read",
            "dates__bad_date": "refused",
            "closing__basic": "read",
            "closing__errors": "error",
        }
        for name, want in expected.items():
            kind = name.partition("__")[0]
            with self.subTest(name=name):
                self.assertEqual(outcome(kind, (CORPUS / name).read_bytes(), module)[0], want)

    def test_other_events_are_refused(self) -> None:
        with self.assertRaises(cla.ClaInputError):
            ps.parse_event("pull_request", (CORPUS / "event__basic").read_bytes())


# --- Mutation fuzzing ---------------------------------------------------------

VALUES: list[object] = [
    None, True, False, 0, 1, -1, 7.0, 2**53, 2**53 - 1, "", "x", SHA_A, SHA_A.upper(), SHA_A[:39],
    "alice", "-alice", "OPEN", "CLOSED", "MERGED", "open", "PR_kwDO", "PR kw", "a=b", "x" * 100, "x" * 101,
    "Queued", "In review", "In progress", "ProjectV2SingleSelectField", "ProjectV2Field", "pull_request",
    "push", "line\nbreak", "2026-12-31", "2026-12-31T08:00:00Z", "2026-1-31", "assigned", "milestoned", "labeled", "security", "bug", "x" * 50, "x" * 51, "closed", "opened", "PVT_1", "Y3Vyc29y", "bad cursor", [], {}, [1], {"id": 1}, {"message": "boom"}, [{"message": "boom"}],
]

#: Byte fragments the raw mutator splices in.
FRAGMENTS = [b"{", b"}", b"[", b"]", b",", b":", b'"', b"\\", b"\\u0000", b"NaN", b"Infinity", b"1e999", b"\xff", b"\x00", b" "]


def mutate_value(rng: random.Random, value: object, depth: int = 0) -> object:
    """Returns a structurally mutated copy of a decoded JSON value."""
    if isinstance(value, dict) and value and rng.random() < 0.8:
        key = rng.choice(list(value))
        op = rng.random()
        if op < 0.2:
            del value[key]
        elif op < 0.5 or depth > 6:
            value[key] = copy.deepcopy(rng.choice(VALUES))
        else:
            value[key] = mutate_value(rng, value[key], depth + 1)
        return value
    if isinstance(value, list) and value and rng.random() < 0.8:
        i = rng.randrange(len(value))
        op = rng.random()
        if op < 0.2:
            del value[i]
        elif op < 0.3:
            value.append(copy.deepcopy(value[i]))
        elif op < 0.5 or depth > 6:
            value[i] = copy.deepcopy(rng.choice(VALUES))
        else:
            value[i] = mutate_value(rng, value[i], depth + 1)
        return value
    return copy.deepcopy(rng.choice(VALUES))


def mutate(rng: random.Random, raw: bytes) -> bytes:
    """Mutates a corpus document structurally, then sometimes byte by byte."""
    if rng.random() < 0.85:
        try:
            doc = json.loads(raw)
            for _ in range(rng.randint(1, 3)):
                doc = mutate_value(rng, doc)
            raw = json.dumps(doc, ensure_ascii=rng.random() < 0.5).encode("utf-8")
        except (ValueError, RecursionError):
            pass  # Not JSON: mutate the bytes only.
    if rng.random() < 0.3:
        for _ in range(rng.randint(1, 3)):
            pos = rng.randint(0, len(raw))
            raw = raw[:pos] + rng.choice(FRAGMENTS) + raw[pos + rng.randint(0, 2):]
    return raw


class MutationFuzzTests(unittest.TestCase):
    """Seeded mutation fuzzing over the corpus, replayable from the seed."""

    ITERATIONS = 6000

    def test_mutations_match_oracle(self) -> None:
        cases = corpus()
        rng = random.Random(20261202)
        for n in range(self.ITERATIONS):
            kind, case, raw = rng.choice(cases)
            mutated = mutate(rng, raw)
            assert_matches(self, kind, mutated, f"iteration {n} from {kind}__{case}: {mutated[:200]!r}")


# --- End to end ----------------------------------------------------------------

STATUS_NAMES = ["Backlog", "Ready", "In progress", "In review", "Queued", "Done"]
#: The Priority options the workflow sets; the field's Urgent is left to people.
PRIORITY_NAMES = ["High", "Medium", "Low"]


class FakeGitHub:
    """The REST and GraphQL calls the script makes, in memory."""

    def __init__(self) -> None:
        self.pulls: dict[int, dict] = {}
        self.items: dict[str, str] = {}
        self.status: dict[str, str] = {}
        self.options = [{"id": f"opt{i}", "name": n} for i, n in enumerate(STATUS_NAMES)]
        self.graphql_calls = 0
        self.fail_mutations = False
        #: Milestone entries: (kind, state, project item ids on PVT_1).
        self.milestone: list[tuple[str, str, list[str]]] = []
        self.archived: list[str] = []
        #: Pull requests that merge right after the run writes their status.
        self.merge_on_write: set[int] = set()
        #: Issues by number: (state, labels).
        self.issues: dict[int, tuple[str, list[str]]] = {}
        #: Issue numbers that have an assignee, and milestone due times by issue.
        self.assigned: set[int] = set()
        self.due: dict[int, str] = {}
        #: Date field values by (issue, field id).
        self.dates: dict[tuple[int, int], str] = {}
        self.date_writes = 0
        #: Issues each pull request closes: (repository, number).
        self.closes: dict[int, list[tuple[str, int]]] = {}
        #: Priority by issue number.
        self.priority: dict[int, str] = {}
        self.priority_writes = 0
        self.fail_rest_writes = False

    def add_pull(self, number: int, state: str = "OPEN", draft: bool = False, queued: bool = False, sha: str = SHA_A, repo_id: int = 555) -> None:
        self.pulls[number] = {"state": state, "draft": draft, "queued": queued, "sha": sha, "repo_id": repo_id}

    def ref(self, number: int) -> dict:
        pull = self.pulls[number]
        return {
            "number": number,
            "state": "open" if pull["state"] == "OPEN" else "closed",
            "head": {"sha": pull["sha"], "repo": {"id": pull["repo_id"]}},
        }

    def field_values(self, number: int) -> bytes:
        values = [{"issue_field_id": 12, "data_type": "date", "value": "2026-12-01", "single_select_option": None}]
        for (issue, field), date in self.dates.items():
            if issue == number:
                values.append({"issue_field_id": field, "data_type": "date", "value": date, "single_select_option": None})
        if number in self.priority:
            name = self.priority[number]
            values.append({"issue_field_id": 77, "data_type": "single_select", "value": name, "single_select_option": {"id": 1, "name": name, "color": "red"}})
        return json.dumps(values).encode()

    def rest(self, method: str, path: str, body: dict | None) -> tuple[int, bytes]:
        prefix = "repos/bookclerk/bookclerk/"
        assert path.startswith(prefix), (method, path)
        route = path[len(prefix):].partition("?")[0]
        parts = route.split("/")
        if parts[0] == "issues" and len(parts) == 3 and parts[2] == "issue-field-values":
            number = int(parts[1])
            if method == "POST":
                if self.fail_rest_writes:
                    return 403, b'{"message": "Must have push access"}'
                (entry,) = body["issue_field_values"]
                if entry["field_id"] in (78, 79):
                    self.dates[(number, entry["field_id"])] = entry["value"]
                    self.date_writes += 1
                    return 200, self.field_values(number)
                assert entry["field_id"] == 77 and entry["value"] in PRIORITY_NAMES
                self.priority[number] = entry["value"]
                self.priority_writes += 1
                return 200, self.field_values(number)
            assert method == "GET"
            return 200, self.field_values(number)
        assert method == "GET", (method, path)
        if parts[0] == "issues" and len(parts) == 2:
            state, labels = self.issues[int(parts[1])]
            number = int(parts[1])
            milestone = {"number": 3, "due_on": self.due[number]} if number in self.due else None
            assignees = [{"login": "alice"}] if number in self.assigned else []
            doc = {"number": number, "state": state, "labels": [{"name": n} for n in labels], "assignees": assignees, "milestone": milestone}
            return 200, json.dumps(doc).encode()
        if parts[0] == "commits" and parts[2] == "pulls":
            refs = [self.ref(n) for n, p in self.pulls.items() if p["sha"] == parts[1] and p["repo_id"] == 555]
            return 200, json.dumps(refs).encode()
        if parts == ["pulls"]:
            refs = [self.ref(n) for n, p in self.pulls.items() if p["repo_id"] != 555 and p["state"] == "OPEN"]
            return 200, json.dumps(refs).encode()
        raise AssertionError(path)

    def graphql(self, method: str, path: str, body: dict | None) -> tuple[int, bytes]:
        assert method == "POST" and path == "graphql" and body is not None
        self.graphql_calls += 1
        query, variables = body["query"], body["variables"]
        if query == ps.PULL_QUERY:
            pull = self.pulls[variables["number"]]
            doc = {"id": f"PR_{variables['number']}", "state": pull["state"], "isDraft": pull["draft"], "isInMergeQueue": pull["queued"]}
            return 200, json.dumps({"data": {"repository": {"pullRequest": doc}}}).encode()
        if query == ps.CLOSING_QUERY:
            nodes = [{"number": n, "repository": {"nameWithOwner": r}} for r, n in self.closes.get(variables["number"], [])]
            return 200, json.dumps({"data": {"repository": {"pullRequest": {"closingIssuesReferences": {"nodes": nodes}}}}}).encode()
        if query == ps.PROJECT_QUERY:
            assert variables == {"org": "Bookclerk", "number": 1}
            field = {"__typename": "ProjectV2SingleSelectField", "id": "PVTSSF_1", "options": self.options}
            return 200, json.dumps({"data": {"organization": {"projectV2": {"id": "PVT_1", "field": field}}}}).encode()
        if "milestone(number: $number)" in query:
            assert variables["number"] == 3
            kind = "issues" if "issues(" in query else "pullRequests"
            states = ["CLOSED"] if kind == "issues" else ["CLOSED", "MERGED"]
            entries = [e for e in self.milestone if e[0] == kind and e[1] in states]
            start = int(variables["after"] or 0)
            chunk = entries[start:start + 50]
            more = start + 50 < len(entries)
            nodes = [{"projectItems": {"nodes": [{"id": i, "project": {"id": "PVT_1"}} for i in items if i not in self.archived] + [{"id": "PVTI_elsewhere", "project": {"id": "PVT_9"}}]}} for _, _, items in chunk]
            page = {"pageInfo": {"hasNextPage": more, "endCursor": str(start + 50) if more else None}, "nodes": nodes}
            return 200, json.dumps({"data": {"repository": {"milestone": {kind: page}}}}).encode()
        if self.fail_mutations:
            return 200, json.dumps({"errors": [{"message": "Resource not accessible by integration"}]}).encode()
        if query == ps.ADD_ITEM:
            item = self.items.setdefault(variables["content"], f"PVTI_{len(self.items) + 1}")
            return 200, json.dumps({"data": {"addProjectV2ItemById": {"item": {"id": item}}}}).encode()
        if query == ps.ARCHIVE_ITEM:
            self.archived.append(variables["item"])
            return 200, json.dumps({"data": {"archiveProjectV2Item": {"item": {"id": variables["item"]}}}}).encode()
        if query == ps.SET_STATUS:
            name = next(o["name"] for o in self.options if o["id"] == variables["option"])
            self.status[variables["item"]] = name
            for number in list(self.merge_on_write):
                if self.items.get(f"PR_{number}") == variables["item"]:
                    self.pulls[number]["state"] = "MERGED"
                    self.merge_on_write.discard(number)
            return 200, json.dumps({"data": {"updateProjectV2ItemFieldValue": {"projectV2Item": {"id": variables["item"]}}}}).encode()
        raise AssertionError(query)

    def status_of(self, number: int) -> str | None:
        item = self.items.get(f"PR_{number}")
        return None if item is None else self.status.get(item)


def run_main(gh: FakeGitHub, owner: str = "bookclerk", repo_id: int = 555, sha: str = SHA_A, env: dict | None = None, payload: dict | None = None) -> int:
    """Runs ``main`` for one trigger run (or ``payload``) and returns its exit code."""
    run = {"event": "pull_request", "head_sha": sha, "head_branch": "feature", "head_repository": {"id": repo_id, "owner": {"login": owner}}}
    with tempfile.NamedTemporaryFile("wb", suffix=".json", delete=False) as handle:
        handle.write(json.dumps(payload if payload is not None else {"workflow_run": run}).encode())
    base = {
        "GITHUB_REPOSITORY": "bookclerk/bookclerk",
        "GITHUB_EVENT_NAME": "workflow_run",
        "GITHUB_EVENT_PATH": handle.name,
        "GITHUB_TOKEN": "t",
        "PROJECT_APP_TOKEN": "app",
        "PROJECT_OWNER": "Bookclerk",
        "PROJECT_NUMBER": "1",
        "START_FIELD_ID": "78",
    }
    original = ps.urllib_transport
    ps.urllib_transport = lambda token, url: gh.graphql if token == "app" else gh.rest
    try:
        with contextlib.redirect_stderr(io.StringIO()), contextlib.redirect_stdout(io.StringIO()):
            return ps.main(base | (env or {}))
    finally:
        ps.urllib_transport = original
        Path(handle.name).unlink()


class EndToEndTests(unittest.TestCase):
    """Runs the script over a fake GitHub."""

    def test_each_open_state_gets_its_status(self) -> None:
        for draft, queued, want in ((False, False, "In review"), (True, False, "In progress"), (False, True, "Queued")):
            with self.subTest(draft=draft, queued=queued):
                gh = FakeGitHub()
                gh.add_pull(7, draft=draft, queued=queued)
                self.assertEqual(run_main(gh), 0)
                self.assertEqual(gh.status_of(7), want)

    def test_a_merge_during_the_run_ends_on_done(self) -> None:
        gh = FakeGitHub()
        gh.add_pull(7)
        gh.merge_on_write.add(7)
        self.assertEqual(run_main(gh), 0)
        self.assertEqual(gh.status_of(7), "Done")

    def test_an_open_pull_request_starts_the_open_issues_it_closes(self) -> None:
        gh = FakeGitHub()
        gh.add_pull(7, draft=True)
        gh.closes[7] = [("Bookclerk/bookclerk", 4), ("Bookclerk/bookclerk", 5), ("someone/else", 6), ("Bookclerk/bookclerk", 8)]
        gh.issues.update({4: ("open", []), 5: ("open", []), 8: ("closed", [])})
        gh.dates[(5, 78)] = "2026-01-05"
        self.assertEqual(run_main(gh), 0)
        self.assertEqual(gh.dates, {(4, 78): TODAY, (5, 78): "2026-01-05"})

    def test_a_pull_request_run_needs_the_start_field(self) -> None:
        gh = FakeGitHub()
        gh.add_pull(7)
        self.assertEqual(run_main(gh, env={"START_FIELD_ID": ""}), 1)
        self.assertEqual(gh.items, {})

    def test_closed_and_merged_pull_requests_are_left_alone(self) -> None:
        for state in ("CLOSED", "MERGED"):
            with self.subTest(state=state):
                gh = FakeGitHub()
                gh.add_pull(7, state=state)
                self.assertEqual(run_main(gh), 0)
                self.assertEqual(gh.items, {})

    def test_a_status_change_reuses_the_item(self) -> None:
        gh = FakeGitHub()
        gh.add_pull(7, draft=True)
        self.assertEqual(run_main(gh), 0)
        gh.pulls[7]["draft"] = False
        self.assertEqual(run_main(gh), 0)
        gh.pulls[7]["queued"] = True
        self.assertEqual(run_main(gh), 0)
        self.assertEqual(len(gh.items), 1)
        self.assertEqual(gh.status_of(7), "Queued")

    def test_a_forks_pull_request_is_found_by_branch(self) -> None:
        gh = FakeGitHub()
        gh.add_pull(9, repo_id=700)
        self.assertEqual(run_main(gh, owner="alice", repo_id=700), 0)
        self.assertEqual(gh.status_of(9), "In review")

    def test_no_pull_request_on_the_head_does_nothing(self) -> None:
        gh = FakeGitHub()
        gh.add_pull(7, sha=SHA_B)
        self.assertEqual(run_main(gh), 0)
        self.assertEqual(gh.graphql_calls, 0)

    def test_a_missing_option_fails(self) -> None:
        gh = FakeGitHub()
        gh.options = [o for o in gh.options if o["name"] != "In review"]
        gh.add_pull(7)
        self.assertEqual(run_main(gh), 1)
        self.assertEqual(gh.items, {})

    def test_a_refused_write_fails(self) -> None:
        gh = FakeGitHub()
        gh.fail_mutations = True
        gh.add_pull(7)
        self.assertEqual(run_main(gh), 1)

    def test_bad_environment_fails(self) -> None:
        for env in ({"GITHUB_REPOSITORY": "nope"}, {"PROJECT_OWNER": "-x"}, {"PROJECT_NUMBER": "x"}, {"PROJECT_NUMBER": "0"}, {"GITHUB_EVENT_NAME": "push"}):
            with self.subTest(env=env):
                gh = FakeGitHub()
                gh.add_pull(7)
                self.assertEqual(run_main(gh, env=env), 1)
                self.assertEqual(gh.items, {})

    def test_closing_a_milestone_archives_its_finished_items(self) -> None:
        gh = FakeGitHub()
        gh.milestone = [("issues", "CLOSED", ["PVTI_i1"]), ("issues", "OPEN", ["PVTI_i2"]), ("pullRequests", "MERGED", ["PVTI_p1"]), ("pullRequests", "CLOSED", ["PVTI_p2"]), ("pullRequests", "OPEN", ["PVTI_p3"])]
        gh.milestone += [("issues", "CLOSED", [f"PVTI_bulk{n}"]) for n in range(120)]
        event = {"action": "closed", "milestone": {"number": 3}}
        self.assertEqual(run_main(gh, env={"GITHUB_EVENT_NAME": "milestone"}, payload=event), 0)
        self.assertEqual(sorted(gh.archived), sorted(["PVTI_i1", "PVTI_p1", "PVTI_p2"] + [f"PVTI_bulk{n}" for n in range(120)]))
        self.assertNotIn("PVTI_elsewhere", gh.archived)

    def test_other_milestone_actions_do_nothing(self) -> None:
        gh = FakeGitHub()
        gh.milestone = [("issues", "CLOSED", ["PVTI_i1"])]
        event = {"action": "edited", "milestone": {"number": 3}}
        self.assertEqual(run_main(gh, env={"GITHUB_EVENT_NAME": "milestone"}, payload=event), 0)
        self.assertEqual(gh.graphql_calls, 0)

    def test_a_refused_archive_fails(self) -> None:
        gh = FakeGitHub()
        gh.fail_mutations = True
        gh.milestone = [("issues", "CLOSED", ["PVTI_i1"])]
        event = {"action": "closed", "milestone": {"number": 3}}
        self.assertEqual(run_main(gh, env={"GITHUB_EVENT_NAME": "milestone"}, payload=event), 1)

    def triage(self, gh: FakeGitHub, action: str = "labeled", number: int = 4, env: dict | None = None) -> int:
        base = {"GITHUB_EVENT_NAME": "issues", "PRIORITY_FIELD_ID": "77", "TARGET_FIELD_ID": "79"}
        return run_main(gh, env=base | (env or {}), payload={"action": action, "issue": {"number": number}})

    def test_labels_set_the_priority_they_imply(self) -> None:
        cases = (
            (["security"], "High"),
            (["fuzz-crash", "priority:low"], "High"),
            (["bug", "diagnostics"], "Medium"),
            (["bug", "diagnostics", "priority:low"], "Medium"),
            (["bug", "priority:high"], "High"),
            (["enhancement", "priority:medium"], "Medium"),
            (["review-followup", "priority:low"], "Low"),
            (["bug", "review-followup"], None),
            ([], None),
        )
        for labels, want in cases:
            with self.subTest(labels=labels):
                gh = FakeGitHub()
                gh.issues[4] = ("open", labels)
                self.assertEqual(self.triage(gh), 0)
                self.assertEqual(gh.priority.get(4), want)
                self.assertEqual(gh.graphql_calls, 0)

    def test_a_label_change_moves_the_priority(self) -> None:
        gh = FakeGitHub()
        gh.issues[4] = ("open", ["priority:low"])
        self.assertEqual(self.triage(gh, "opened"), 0)
        gh.issues[4] = ("open", ["priority:high"])
        self.assertEqual(self.triage(gh), 0)
        gh.issues[4] = ("open", ["priority:medium"])
        self.assertEqual(self.triage(gh, "unlabeled"), 0)
        self.assertEqual(gh.priority[4], "Medium")
        self.assertEqual(gh.priority_writes, 3)

    def test_an_unchanged_priority_is_not_written_again(self) -> None:
        gh = FakeGitHub()
        gh.issues[4] = ("open", ["security"])
        self.assertEqual(self.triage(gh), 0)
        self.assertEqual(self.triage(gh), 0)
        self.assertEqual(gh.priority_writes, 1)

    def test_a_label_without_a_priority_keeps_a_persons_choice(self) -> None:
        gh = FakeGitHub()
        gh.priority[4] = "Urgent"
        gh.issues[4] = ("open", ["enhancement"])
        self.assertEqual(self.triage(gh), 0)
        self.assertEqual(gh.priority[4], "Urgent")

    def test_closed_issues_and_other_actions_are_left_alone(self) -> None:
        gh = FakeGitHub()
        gh.issues[4] = ("closed", ["security"])
        self.assertEqual(self.triage(gh), 0)
        gh.issues[4] = ("open", ["security"])
        self.assertEqual(self.triage(gh, "edited"), 0)
        self.assertEqual(gh.priority, {})

    def test_a_refused_priority_write_fails(self) -> None:
        gh = FakeGitHub()
        gh.fail_rest_writes = True
        gh.issues[4] = ("open", ["security"])
        self.assertEqual(self.triage(gh), 1)

    def test_a_missing_field_id_fails(self) -> None:
        for name in ("PRIORITY_FIELD_ID", "START_FIELD_ID", "TARGET_FIELD_ID"):
            for value in ("", "x", "0"):
                with self.subTest(name=name, value=value):
                    gh = FakeGitHub()
                    gh.issues[4] = ("open", ["security"])
                    self.assertEqual(self.triage(gh, env={name: value}), 1)
                    self.assertEqual(gh.priority, {})

    def test_assigning_an_issue_starts_it_once(self) -> None:
        gh = FakeGitHub()
        gh.issues[4] = ("open", [])
        self.assertEqual(self.triage(gh, "opened"), 0)
        self.assertEqual(gh.dates, {})
        gh.assigned.add(4)
        self.assertEqual(self.triage(gh, "assigned"), 0)
        self.assertEqual(gh.dates, {(4, 78): TODAY})
        gh.dates[(4, 78)] = "2026-01-05"
        self.assertEqual(self.triage(gh, "assigned"), 0)
        self.assertEqual(gh.dates, {(4, 78): "2026-01-05"})
        self.assertEqual(gh.date_writes, 1)

    def test_a_closed_issue_is_not_started(self) -> None:
        gh = FakeGitHub()
        gh.issues[4] = ("closed", [])
        gh.assigned.add(4)
        gh.due[4] = "2026-12-31T08:00:00Z"
        self.assertEqual(self.triage(gh, "assigned"), 0)
        self.assertEqual(gh.dates, {})

    def test_a_milestone_due_date_sets_an_empty_target(self) -> None:
        gh = FakeGitHub()
        gh.issues[4] = ("open", [])
        gh.due[4] = "2026-12-31T08:00:00Z"
        self.assertEqual(self.triage(gh, "milestoned"), 0)
        self.assertEqual(gh.dates, {(4, 79): "2026-12-31"})
        gh.due[4] = "2027-03-01T08:00:00Z"
        self.assertEqual(self.triage(gh, "milestoned"), 0)
        self.assertEqual(gh.dates, {(4, 79): "2026-12-31"})

    def test_a_milestone_without_a_due_date_leaves_the_target(self) -> None:
        gh = FakeGitHub()
        gh.issues[4] = ("open", [])
        self.assertEqual(self.triage(gh, "milestoned"), 0)
        self.assertEqual(gh.dates, {})

    def test_priority_names_match_the_field(self) -> None:
        self.assertEqual([p.value for p in ps.Priority], PRIORITY_NAMES)
        self.assertEqual(sorted(ps.Priority, key=lambda p: -p.rank), list(ps.Priority))

    def test_status_names_match_the_project(self) -> None:
        self.assertTrue({s.value for s in ps.Status} <= set(STATUS_NAMES))


if __name__ == "__main__":
    unittest.main()
