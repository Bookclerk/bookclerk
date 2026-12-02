#!/usr/bin/env python3
"""Issue triage: seed corpus replay, mutation fuzzing, decisions and end-to-end runs.

``issue_triage.py`` reads the ``issues`` and ``workflow_run`` event payloads
and GitHub's GraphQL answers about issues and pull requests, then writes
organization issue fields. Label names and pull request branches in them
are chosen by contributors, so every parser is an untrusted-input boundary.
Each corpus file is named ``<kind>__<case>``; every corpus input and every
mutation of one must be refused with ``ClaInputError`` or read exactly as
the oracle below reads it. The oracle walks each document field by field
with exact type checks instead of reusing the module's helpers or
patterns. The decision tests pin the Priority and Start date rules, and the
end-to-end tests drive ``run`` over a fake GitHub to check what is written.
"""

from __future__ import annotations

import copy
import datetime
import importlib.util
import json
import random
import sys
import unittest
from pathlib import Path
from types import ModuleType

ROOT = Path(__file__).resolve().parents[2]
CORPUS = Path(__file__).resolve().parent / "issue_triage_corpus"


def _load(name: str, path: Path) -> ModuleType:
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise RuntimeError(path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


# `issue_triage` imports `cla_check` by name, as it does when the workflow
# runs it from scripts/.
cla = _load("cla_check", ROOT / "scripts" / "cla_check.py")
tri = _load("issue_triage", ROOT / "scripts" / "issue_triage.py")

#: The head the ``run__pull_request`` seed names.
HEAD = cla.RunHead(sha="f79e9354ef80cf8fc21cc6afc9f7c9fa18e92f2d", branch="claude/project-thread-w04gao", repo_id=1306165442, owner="Bookclerk")


class Refused(Exception):
    """The oracle refuses the input."""


# --- Oracle --------------------------------------------------------------------

ID_CHARS = set("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_=-")
DIGITS = set("0123456789")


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
    if type(value) is not dict:
        raise Refused
    return value


def o_str(value: object) -> str:
    if type(value) is not str:
        raise Refused
    return value


def o_list(value: object, limit: int) -> list:
    if type(value) is not list or len(value) > limit:
        raise Refused
    return value


def o_nodes(value: object, limit: int) -> list:
    return o_list(o_obj(value).get("nodes"), limit)


def o_pos(value: object) -> int:
    if type(value) is not int or value < 1 or value > 2**53 - 1:
        raise Refused
    return value


def o_node_id(value: object) -> str:
    text = o_str(value)
    if not 1 <= len(text) <= 100 or any(c not in ID_CHARS for c in text):
        raise Refused
    return text


def o_label(value: object) -> str:
    text = o_str(value)
    if not 1 <= len(text) <= 50 or not text.isprintable():
        raise Refused
    return text


def o_date(text: str) -> str:
    if len(text) != 10 or text[4] != "-" or text[7] != "-" or any(c not in DIGITS for c in text[:4] + text[5:7] + text[8:]):
        raise Refused
    try:
        datetime.date(int(text[:4]), int(text[5:7]), int(text[8:]))
    except ValueError:
        raise Refused
    return text


def o_stamp_day(text: str) -> str | None:
    """The day of a ``YYYY-MM-DDTHH:MM:SSZ`` timestamp, or ``None`` when it is not one."""
    if len(text) != 20 or text[10] != "T" or text[13] != ":" or text[16] != ":" or text[19] != "Z":
        return None
    if any(c not in DIGITS for c in text[11:13] + text[14:16] + text[17:19]):
        return None
    day = text[:10]
    if len(day) != 10 or day[4] != "-" or day[7] != "-" or any(c not in DIGITS for c in day[:4] + day[5:7] + day[8:]):
        return None
    return day


def o_data(raw: bytes, missing: list | None = None) -> dict:
    doc = o_obj(o_json(raw))
    if "errors" in doc and doc["errors"] is not None:
        for error in o_list(doc["errors"], 50):
            error = o_obj(error)
            if missing is None or error.get("type") != "NOT_FOUND" or error.get("path") != missing:
                raise Refused
    return o_obj(doc.get("data"))


LEVELS = ["Urgent", "High", "Medium", "Low"]


def o_fields(value: object) -> tuple:
    """(priority id, {level name: option id}, start id)."""
    priority = None
    options: dict[str, str] = {}
    start = None
    for node in o_nodes(value, 50):
        node = o_obj(node)
        kind = o_str(node.get("__typename"))
        if kind == "IssueFieldSingleSelect":
            name = o_str(node.get("name"))
        elif kind == "IssueFieldDate":
            name = o_str(node.get("name"))
        else:
            continue
        if name == "Priority":
            if kind != "IssueFieldSingleSelect" or priority is not None:
                raise Refused
            priority = o_node_id(node.get("id"))
            for option in o_list(node.get("options"), 50):
                option = o_obj(option)
                option_name = o_str(option.get("name"))
                option_id = o_node_id(option.get("id"))
                if option_name in LEVELS:
                    if option_name in options:
                        raise Refused
                    options[option_name] = option_id
        elif name == "Start date":
            if kind != "IssueFieldDate" or start is not None:
                raise Refused
            start = o_node_id(node.get("id"))
    if priority is None or start is None or sorted(options) != sorted(LEVELS):
        raise Refused
    return priority, options, start


def o_issue(value: object, fields: tuple) -> tuple:
    """(id, number, open, labels, priority, start); priority is a level name, '?' or None."""
    priority_id, options, start_id = fields
    node = o_obj(value)
    state = node.get("state")
    if state != "OPEN" and state != "CLOSED":
        raise Refused
    labels = frozenset(o_label(o_obj(entry).get("name")) for entry in o_nodes(node.get("labels"), 100))
    priority = None
    start = None
    seen = set()
    names = {option_id: name for name, option_id in options.items()}
    for entry in o_nodes(node.get("issueFieldValues"), 50):
        entry = o_obj(entry)
        kind = o_str(entry.get("__typename"))
        if kind != "IssueFieldSingleSelectValue" and kind != "IssueFieldDateValue":
            continue
        field_id = o_node_id(o_obj(entry.get("field")).get("id"))
        if field_id in seen:
            raise Refused
        seen.add(field_id)
        if field_id == priority_id:
            if kind != "IssueFieldSingleSelectValue":
                raise Refused
            priority = names.get(o_node_id(entry.get("optionId")), "?")
        elif field_id == start_id:
            if kind != "IssueFieldDateValue":
                raise Refused
            text = o_str(entry.get("value"))
            day = o_stamp_day(text)
            start = o_date(text if day is None else day)
    return (o_node_id(node.get("id")), o_pos(node.get("number")), state == "OPEN", labels, priority, start)


def oracle(kind: str, raw: bytes) -> object:
    """Reads a corpus document the way the module should, or raises ``Refused``."""
    if kind == "event":
        doc = o_obj(o_json(raw))
        action = o_str(doc.get("action"))
        if action not in ("opened", "reopened", "labeled", "assigned"):
            raise Refused
        number = o_pos(o_obj(doc.get("issue")).get("number"))
        label = o_label(o_obj(doc.get("label")).get("name")) if action == "labeled" else None
        return (action, number, label)
    if kind == "run":
        run = o_obj(o_obj(o_json(raw)).get("workflow_run"))
        if run.get("conclusion") != "success" or run.get("event") != "pull_request":
            raise Refused
        repo = o_obj(run.get("head_repository"))
        owner = o_str(o_obj(repo.get("owner")).get("login"))
        if not 1 <= len(owner) <= 39 or not owner[0].isascii() or not owner[0].isalnum():
            raise Refused
        if any(not (c.isascii() and (c.isalnum() or c == "-")) for c in owner):
            raise Refused
        branch = o_str(run.get("head_branch"))
        if not 1 <= len(branch) <= 255 or not branch.isprintable():
            raise Refused
        sha = o_str(run.get("head_sha"))
        if len(sha) != 40 or any(c not in "0123456789abcdef" for c in sha):
            raise Refused
        return (sha, branch, o_pos(repo.get("id")), owner)
    if kind == "issue":
        repo = o_obj(o_data(raw, ["repository", "issue"]).get("repository"))
        fields = o_fields(repo.get("issueFields"))
        issue = repo.get("issue")
        return (fields, None if issue is None else o_issue(issue, fields))
    if kind == "pulls":
        repo = o_obj(o_data(raw).get("repository"))
        fields = o_fields(repo.get("issueFields"))
        kept = []
        for node in o_nodes(repo.get("pullRequests"), 20):
            node = o_obj(node)
            head_repo = node.get("headRepository")
            repo_id = None if head_repo is None else o_pos(o_obj(head_repo).get("databaseId"))
            sha = o_str(node.get("headRefOid"))
            day = o_stamp_day(o_str(node.get("createdAt")))
            if day is None:
                raise Refused
            number = o_pos(node.get("number"))
            closes = [o_issue(issue, fields) for issue in o_nodes(node.get("closingIssuesReferences"), 25)]
            if sha == HEAD.sha and repo_id == HEAD.repo_id:
                kept.append((number, o_date(day), closes))
        return (fields, kept)
    raise AssertionError(kind)


# --- Module side, normalized like the oracle ------------------------------------


def n_fields(fields: object) -> tuple:
    return (fields.priority_id, {level.value: option for level, option in fields.options.items()}, fields.start_id)


def n_issue(issue: object) -> tuple:
    priority = None if issue.priority is None else ("?" if issue.priority.level is None else issue.priority.level.value)
    return (issue.id, issue.number, issue.open, issue.labels, priority, issue.start)


def module(kind: str, raw: bytes) -> object:
    """Reads a corpus document with the module, normalized like ``oracle``."""
    if kind == "event":
        event = tri.parse_issue_event(raw)
        return (event.action.value, event.number, event.label)
    if kind == "run":
        head = tri.parse_workflow_run(raw)
        return (head.sha, head.branch, head.repo_id, head.owner)
    if kind == "issue":
        fields, issue = tri.parse_issue_answer(raw)
        return (n_fields(fields), None if issue is None else n_issue(issue))
    if kind == "pulls":
        fields, pulls = tri.parse_pull_answer(raw, HEAD)
        return (n_fields(fields), [(p.number, p.opened, [n_issue(i) for i in p.closes]) for p in pulls])
    raise AssertionError(kind)


def corpus() -> list[tuple[str, str, bytes]]:
    cases = []
    for path in sorted(CORPUS.iterdir()):
        kind, _, case = path.name.partition("__")
        cases.append((kind, case, path.read_bytes()))
    return cases


def assert_matches(test: unittest.TestCase, kind: str, raw: bytes, where: str) -> None:
    try:
        expected = oracle(kind, raw)
    except Refused:
        expected = Refused
    try:
        got = module(kind, raw)
    except cla.ClaInputError:
        got = Refused
    test.assertEqual(got, expected, where)


class CorpusTests(unittest.TestCase):
    """Every seed parses (or is refused) exactly as the oracle says."""

    def test_corpus_kinds(self) -> None:
        kinds = {kind for kind, _, _ in corpus()}
        self.assertEqual(kinds, {"event", "run", "issue", "pulls"})

    def test_replay(self) -> None:
        for kind, case, raw in corpus():
            assert_matches(self, kind, raw, f"{kind}__{case}")

    def test_seeds_cover_both_outcomes(self) -> None:
        """Each kind has a seed the module accepts and one it refuses, except pulls."""
        for wanted in ("event", "run", "issue"):
            outcomes = set()
            for kind, _, raw in corpus():
                if kind != wanted:
                    continue
                try:
                    module(kind, raw)
                    outcomes.add(True)
                except cla.ClaInputError:
                    outcomes.add(False)
            self.assertEqual(outcomes, {True, False}, wanted)


#: Values the structural mutator swaps in.
VALUES: list[object] = [
    None, True, False, 0, -1, 1, 2**53, 1.5, "", "x", "OPEN", "CLOSED", "NOT_FOUND", "priority:urgent", "security",
    "IssueFieldSingleSelect", "IssueFieldDate", "IssueFieldSingleSelectValue", "IssueFieldDateValue", "Priority",
    "Start date", "Urgent", "2026-02-30", "2026-12-01", "2026-12-01T00:00:00Z", "a" * 40, "\u0000", "x" * 60,
    [], {}, [{}], {"nodes": []}, {"nodes": [{}]}, ["repository", "issue"],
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
        elif op < 0.5 or depth > 8:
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
        elif op < 0.5 or depth > 8:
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

    def test_fuzzed_changes_respect_the_rules(self) -> None:
        """No change ever clears a field, moves a Start date or touches a closed issue's Priority."""
        cases = [(kind, raw) for kind, _, raw in corpus() if kind in ("issue", "pulls")]
        events = [tri.IssueEvent(action=a, number=1, label=label) for a in tri.IssueAction for label in (None, "priority:low", "bug")]
        rng = random.Random(1202)
        for n in range(3000):
            kind, raw = rng.choice(cases)
            mutated = mutate(rng, raw)
            try:
                if kind == "issue":
                    _, issue = tri.parse_issue_answer(mutated)
                    changes = [] if issue is None else [tri.issue_change(rng.choice(events), issue, "2026-12-02")]
                else:
                    _, pulls = tri.parse_pull_answer(mutated, HEAD)
                    changes = tri.pull_changes(pulls)
            except cla.ClaInputError:
                continue
            for change in changes:
                if change.start is not None:
                    self.assertIsNone(change.issue.start, f"iteration {n}")
                if change.priority is not None:
                    self.assertTrue(change.issue.open, f"iteration {n}")
                    current = change.issue.priority
                    self.assertFalse(current is not None and current.level is change.priority, f"iteration {n}")


# --- Decisions -----------------------------------------------------------------

P = tri.Priority


def issue(labels: set[str] = frozenset(), priority: object = None, start: str | None = None, open_: bool = True) -> object:
    value = None if priority is None else tri.PriorityValue(level=None if priority == "?" else priority)
    return tri.Issue(id="I_1", number=1, open=open_, labels=frozenset(labels), priority=value, start=start)


class DecisionTests(unittest.TestCase):
    """The Priority and Start date rules."""

    def test_priority_label_fills_empty(self) -> None:
        self.assertIs(tri.decide_priority(issue({"bug", "priority:medium"}), None), P.MEDIUM)

    def test_most_urgent_priority_label_wins(self) -> None:
        self.assertIs(tri.decide_priority(issue({"priority:low", "priority:high"}), None), P.HIGH)

    def test_added_priority_label_replaces_value(self) -> None:
        self.assertIs(tri.decide_priority(issue({"priority:low"}, P.HIGH), "priority:low"), P.LOW)
        self.assertIs(tri.decide_priority(issue({"priority:low"}, "?"), "priority:low"), P.LOW)

    def test_existing_priority_label_does_not_replace_value(self) -> None:
        self.assertIsNone(tri.decide_priority(issue({"priority:low"}, P.HIGH), "bug"))
        self.assertIsNone(tri.decide_priority(issue({"priority:low"}, P.HIGH), None))

    def test_same_value_is_not_rewritten(self) -> None:
        self.assertIsNone(tri.decide_priority(issue({"priority:high"}, P.HIGH), "priority:high"))

    def test_fallback_rules(self) -> None:
        self.assertIs(tri.decide_priority(issue({"security", "enhancement"}), None), P.URGENT)
        self.assertIs(tri.decide_priority(issue({"fuzz-crash", "bug"}), "bug"), P.URGENT)
        self.assertIs(tri.decide_priority(issue({"diagnostics", "bug"}), None), P.HIGH)
        self.assertIsNone(tri.decide_priority(issue({"diagnostics"}), None))
        self.assertIsNone(tri.decide_priority(issue({"bug", "review-followup"}), None))

    def test_fallback_never_overrides(self) -> None:
        self.assertIsNone(tri.decide_priority(issue({"security"}, P.LOW), "security"))
        self.assertIsNone(tri.decide_priority(issue({"security"}, "?"), "security"))

    def test_priority_label_beats_fallback(self) -> None:
        self.assertIs(tri.decide_priority(issue({"security", "priority:medium"}), None), P.MEDIUM)

    def test_closed_issue_keeps_priority(self) -> None:
        self.assertIsNone(tri.decide_priority(issue({"priority:urgent"}, open_=False), "priority:urgent"))

    def test_start_only_on_assign_and_only_when_empty(self) -> None:
        assigned = tri.IssueEvent(action=tri.IssueAction.ASSIGNED, number=1, label=None)
        opened = tri.IssueEvent(action=tri.IssueAction.OPENED, number=1, label=None)
        self.assertEqual(tri.issue_change(assigned, issue(), "2026-12-02").start, "2026-12-02")
        self.assertIsNone(tri.issue_change(assigned, issue(start="2026-01-01"), "2026-12-02").start)
        self.assertIsNone(tri.issue_change(opened, issue(), "2026-12-02").start)

    def test_pull_changes_take_earliest_pull(self) -> None:
        _, pulls = tri.parse_pull_answer((CORPUS / "pulls__other_heads.json").read_bytes(), HEAD)
        self.assertEqual([p.number for p in pulls], [1569, 9997])
        changes = tri.pull_changes(pulls)
        self.assertEqual([(c.issue.number, c.start, c.priority) for c in changes], [(1568, "2026-11-20", None)])

    def test_mutation_input(self) -> None:
        fields, _ = tri.parse_issue_answer((CORPUS / "issue__open_no_fields.json").read_bytes())
        change = tri.Change(issue=issue(), priority=P.URGENT, start="2026-12-02")
        self.assertEqual(
            tri.mutation_input(change, fields),
            {
                "issueId": "I_1",
                "issueFields": [
                    {"fieldId": "IFSS_kgDOArjPKg", "singleSelectOptionId": "IFSSO_kgDOBMOcmQ"},
                    {"fieldId": "IFD_kgDOArjPKw", "dateValue": "2026-12-02"},
                ],
            },
        )


# --- End to end ----------------------------------------------------------------


class FakeGitHub:
    """Answers the two queries from corpus documents and records mutations."""

    def __init__(self, answer: bytes, mutation_answer: bytes = b'{"data": {"setIssueFieldValue": {"issue": {"id": "I_1"}}}}', status: int = 200) -> None:
        self.answer = answer
        self.mutation_answer = mutation_answer
        self.status = status
        self.writes: list[dict] = []
        self.queries: list[dict] = []

    def send(self, method: str, path: str, body: dict | None) -> tuple[int, bytes]:
        assert method == "POST" and path == "graphql" and body is not None
        if body["query"].startswith("mutation"):
            self.writes.append(body["variables"]["input"])
            return 200, self.mutation_answer
        self.queries.append(body["variables"])
        return self.status, self.answer


def run(event_name: str, event: str, answer: str, fake: FakeGitHub | None = None) -> tuple[list, FakeGitHub]:
    fake = fake or FakeGitHub((CORPUS / answer).read_bytes())
    api = tri.GitHub(fake.send, "Bookclerk/bookclerk")
    written = tri.run(event_name, (CORPUS / event).read_bytes(), api, lambda: "2026-12-02")
    return written, fake


class EndToEndTests(unittest.TestCase):
    """``run`` over a fake GitHub."""

    def test_opened_without_signal_writes_nothing(self) -> None:
        written, fake = run("issues", "event__opened.json", "issue__open_no_fields.json")
        self.assertEqual(written, [])
        self.assertEqual(fake.writes, [])
        self.assertEqual(fake.queries, [{"owner": "Bookclerk", "name": "bookclerk", "number": 1583}])

    def test_assigned_sets_start_date(self) -> None:
        _, fake = run("issues", "event__assigned.json", "issue__open_no_fields.json")
        self.assertEqual(fake.writes, [{"issueId": "I_kwDOTdqAws8AAAABkZ3PzA", "issueFields": [{"fieldId": "IFD_kgDOArjPKw", "dateValue": "2026-12-02"}]}])

    def test_unknown_option_counts_as_set(self) -> None:
        _, fake = run("issues", "event__labeled_type.json", "issue__unknown_option.json")
        self.assertEqual(fake.writes, [])

    def test_missing_issue_writes_nothing(self) -> None:
        written, fake = run("issues", "event__opened.json", "issue__not_found.json")
        self.assertEqual((written, fake.writes), ([], []))

    def test_pull_run_sets_start_date_once(self) -> None:
        _, fake = run("workflow_run", "run__pull_request.json", "pulls__other_heads.json")
        self.assertEqual(fake.writes, [{"issueId": "I_kwDOTdqAws8AAAABkHloHA", "issueFields": [{"fieldId": "IFD_kgDOArjPKw", "dateValue": "2026-11-20"}]}])
        self.assertEqual(fake.queries, [{"owner": "Bookclerk", "name": "bookclerk", "branch": "claude/project-thread-w04gao"}])

    def test_refused_events_write_nothing(self) -> None:
        for event_name, event in (("issues", "event__closed.json"), ("workflow_run", "run__review.json"), ("workflow_run", "run__cancelled.json"), ("push", "event__opened.json")):
            fake = FakeGitHub((CORPUS / "issue__open_no_fields.json").read_bytes())
            with self.assertRaises(cla.ClaInputError):
                run(event_name, event, "", fake)
            self.assertEqual((fake.writes, fake.queries), ([], []), event)

    def test_api_failures_fail_closed(self) -> None:
        fake = FakeGitHub(b"", status=502)
        with self.assertRaises(cla.ApiError):
            run("issues", "event__assigned.json", "", fake)
        fake = FakeGitHub((CORPUS / "issue__errors.json").read_bytes())
        with self.assertRaises(cla.ClaInputError):
            run("issues", "event__assigned.json", "", fake)
        self.assertEqual(fake.writes, [])

    def test_refused_mutation_is_an_error(self) -> None:
        fake = FakeGitHub((CORPUS / "issue__open_no_fields.json").read_bytes(), mutation_answer=b'{"data": null, "errors": [{"type": "FORBIDDEN"}]}')
        with self.assertRaises(cla.ClaInputError):
            run("issues", "event__assigned.json", "", fake)

    def test_main_without_app_token_passes(self) -> None:
        self.assertEqual(tri.main({"GITHUB_REPOSITORY": "Bookclerk/bookclerk"}), 0)
        self.assertEqual(tri.main({"GITHUB_REPOSITORY": "not a repo", "TRIAGE_APP_TOKEN": "t"}), 1)


if __name__ == "__main__":
    unittest.main()
