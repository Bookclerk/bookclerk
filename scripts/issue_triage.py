#!/usr/bin/env python3
"""Fills the organization's Priority and Start date issue fields from events.

The ``Triage`` view of the organization project lists open issues in
``Backlog`` with no Priority. Priority, Effort, Start date and Target date
are organization issue fields: they belong to the issue, show on it and in
every project, and are set with ``setIssueFieldValue``. This script sets two
of them; Effort and Target date stay manual.

The ``Issue triage`` workflow (``.github/workflows/issue-triage.yml``) runs
it on:

- ``issues`` (``opened``, ``reopened``, ``labeled``, ``assigned``). For an
  open issue it picks a Priority with ``decide_priority``:

  - A ``priority:<level>`` label sets that level (the most urgent one when
    there are several). CodeRabbit applies these from the labeling
    instructions in ``.coderabbit.yaml``; maintainers can too. Adding one
    replaces whatever Priority the issue had; one that was already there
    only fills an empty Priority.
  - Otherwise, an empty Priority is filled from ``FALLBACK_RULES``: labels
    that the repository's own automation applies (``security``,
    ``fuzz-crash``, ``diagnostics``), so those issues never wait on
    CodeRabbit.
  - Anything else leaves the issue in Triage for a person.

  ``assigned`` also fills an empty Start date with the day of the run (UTC).

- ``workflow_run`` after the unprivileged ``Maintainer review trigger``
  workflow ran for a pull request (opened, pushed to, reopened, closed).
  For each open or merged pull request whose head is the commit the run
  names, it fills an empty Start date on every issue the pull request
  closes (GitHub's ``closingIssuesReferences``) with the day the pull
  request was opened. This avoids ``pull_request_target``: the run reads
  pull request metadata through the API and never checks out or runs pull
  request code.

A set field is never cleared, and a Start date is never moved. A Priority
option outside ``Priority`` (renamed in the organization's settings) counts
as set by a person.

Everything that parses bytes from GitHub (the event payload and the GraphQL
answers) is sans-IO and fuzzed by ``scripts/tests/test_issue_triage.py``; it
shares ``cla_check``'s JSON readers and ``workflow_run`` reader, so the
checks refuse the same malformed documents. Any input outside the expected
shape fails closed and writes nothing.

Usage (inside the workflow): ``issue_triage.py`` with ``GITHUB_REPOSITORY``,
``GITHUB_EVENT_NAME`` and ``GITHUB_EVENT_PATH`` set, plus
``TRIAGE_APP_TOKEN``, an automation App token with Issues write. Without the
token it prints a warning and exits 0, so a fork without the App passes.
See ``docs/contributing/automation.md#issue-triage``.
"""

from __future__ import annotations

import os
import re
import sys
from dataclasses import dataclass
from datetime import datetime, timezone
from enum import Enum
from typing import Callable

from cla_check import (
    MAX_DOCUMENT_BYTES,
    REPOSITORY,
    ApiError,
    ClaInputError,
    RunHead,
    Transport,
    _id,
    _load_json,
    _object,
    _string,
    parse_run_head,
    urllib_transport,
)

#: The organization issue field the Triage view filters on.
PRIORITY_FIELD = "Priority"

#: The organization issue field filled when work on an issue starts.
START_FIELD = "Start date"

#: Prefix of the labels that name a Priority level.
PRIORITY_LABEL_PREFIX = "priority:"

#: Longest label name GitHub allows, in characters.
MAX_LABEL_CHARS = 50

#: Most labels read from one issue; GitHub caps an issue at 100.
MAX_LABELS = 100

#: Most issue field values read from one issue.
MAX_FIELD_VALUES = 50

#: Most organization issue fields read.
MAX_FIELDS = 50

#: Most pull requests on one head branch read.
MAX_PULLS = 20

#: Most issues one pull request closes that are read.
MAX_CLOSING = 25

#: A GraphQL global node id: base64url-like characters only.
NODE_ID = re.compile(r"[A-Za-z0-9_=-]{1,100}", re.ASCII)

#: An ISO 8601 calendar date, the form ``dateValue`` takes and returns.
DATE = re.compile(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", re.ASCII)

#: An ISO 8601 UTC timestamp as GraphQL returns ``createdAt``.
TIMESTAMP = re.compile(r"([0-9]{4}-[0-9]{2}-[0-9]{2})T[0-9]{2}:[0-9]{2}:[0-9]{2}Z", re.ASCII)


class Priority(Enum):
    """A Priority option, most urgent first; the value is the option's name."""

    #: Security surface, invariants, crashes: drop other work.
    URGENT = "Urgent"
    #: User-facing bugs and regressions.
    HIGH = "High"
    #: Review follow-ups and CI work.
    MEDIUM = "Medium"
    #: Documentation and nice-to-haves.
    LOW = "Low"

    @property
    def rank(self) -> int:
        """Position in urgency order, 0 for the most urgent."""
        return list(Priority).index(self)


#: The label that names each Priority level.
LABEL_PRIORITY: dict[str, Priority] = {f"{PRIORITY_LABEL_PREFIX}{p.name.lower()}": p for p in Priority}

#: Priorities for labels the repository's own automation applies, used only
#: when an issue has no ``priority:`` label and an empty Priority. A rule
#: matches when the issue carries every label in its set; the most urgent
#: match wins.
FALLBACK_RULES: tuple[tuple[frozenset[str], Priority], ...] = (
    (frozenset({"security"}), Priority.URGENT),
    (frozenset({"fuzz-crash"}), Priority.URGENT),
    (frozenset({"diagnostics", "bug"}), Priority.HIGH),
)


class IssueAction(Enum):
    """The ``issues`` event actions the workflow subscribes to."""

    #: A new issue.
    OPENED = "opened"
    #: A closed issue opened again.
    REOPENED = "reopened"
    #: A label was added (by a person, CodeRabbit or automation).
    LABELED = "labeled"
    #: Someone was assigned, which starts work on the issue.
    ASSIGNED = "assigned"


@dataclass(frozen=True)
class IssueEvent:
    """An ``issues`` event payload, reduced to what triage reads."""

    #: What happened.
    action: IssueAction
    #: The issue's number in this repository.
    number: int
    #: The label a ``labeled`` event added; ``None`` for other actions.
    label: str | None


@dataclass(frozen=True)
class Fields:
    """The organization issue fields triage writes, by node id.

    # Invariants
    ``options`` names an option id for every ``Priority``.
    """

    #: The Priority field's node id.
    priority_id: str
    #: Each Priority level's option id.
    options: dict[Priority, str]
    #: The Start date field's node id.
    start_id: str


@dataclass(frozen=True)
class PriorityValue:
    """An issue's Priority: a known level, or an option this script does not know."""

    #: The level, or ``None`` when the option's name is not a ``Priority``.
    level: Priority | None


@dataclass(frozen=True)
class Issue:
    """An issue with the labels and field values triage decides from."""

    #: The issue's node id, for ``setIssueFieldValue``.
    id: str
    #: The issue's number.
    number: int
    #: Whether it is open.
    open: bool
    #: The names of its labels.
    labels: frozenset[str]
    #: Its Priority, or ``None`` when empty.
    priority: PriorityValue | None
    #: Its Start date as ``YYYY-MM-DD``, or ``None`` when empty.
    start: str | None


@dataclass(frozen=True)
class Pull:
    """A pull request on the run's head, with the issues it closes."""

    #: The pull request number.
    number: int
    #: The day it was opened, ``YYYY-MM-DD`` in UTC.
    opened: str
    #: The issues GitHub links it to as closing.
    closes: list[Issue]


@dataclass(frozen=True)
class Change:
    """The field values to write on one issue; ``None`` leaves a field alone."""

    #: The issue to write.
    issue: Issue
    #: The Priority to set.
    priority: Priority | None = None
    #: The Start date to set, ``YYYY-MM-DD``.
    start: str | None = None

    def empty(self) -> bool:
        """Whether the change writes nothing."""
        return self.priority is None and self.start is None


def _node_id(value: object, what: str) -> str:
    """Returns ``value`` as a GraphQL node id.

    # Errors
    ``ClaInputError`` when it is not a string of id characters.
    """
    text = _string(value, what)
    if NODE_ID.fullmatch(text) is None:
        raise ClaInputError(f"{what} is not a node id")
    return text


def _list(value: object, what: str, limit: int) -> list[object]:
    """Returns ``value`` as a JSON array of at most ``limit`` entries.

    # Errors
    ``ClaInputError`` when it is not an array or is longer.
    """
    if not isinstance(value, list):
        raise ClaInputError(f"{what} is not a list")
    if len(value) > limit:
        raise ClaInputError(f"too many {what}")
    return value


def _nodes(value: object, what: str, limit: int) -> list[object]:
    """Returns the ``nodes`` of a GraphQL connection object.

    # Errors
    ``ClaInputError`` when ``value`` is not a connection or has too many nodes.
    """
    return _list(_object(value, what).get("nodes"), what, limit)


def _label(value: object) -> str:
    """Returns ``value`` as a label name.

    # Errors
    ``ClaInputError`` when it is not a printable string of 1 to
    ``MAX_LABEL_CHARS`` characters.
    """
    name = _string(value, "label name")
    if not 1 <= len(name) <= MAX_LABEL_CHARS or not name.isprintable():
        raise ClaInputError("label name is malformed")
    return name


def _date(value: object, what: str) -> str:
    """Returns ``value`` as a ``YYYY-MM-DD`` date that exists.

    # Errors
    ``ClaInputError`` when it is not one.
    """
    text = _string(value, what)
    if DATE.fullmatch(text) is None:
        raise ClaInputError(f"{what} is not a date")
    try:
        datetime.strptime(text, "%Y-%m-%d")
    except ValueError as err:
        raise ClaInputError(f"{what} is not a date") from err
    return text


def _graphql_data(raw: bytes, missing: list[str] | None = None) -> dict[str, object]:
    """Returns the ``data`` object of a GraphQL answer that has no errors.

    # Arguments
    * ``raw``: the answer's bytes.
    * ``missing``: the path of the one object that may be absent; a
      ``NOT_FOUND`` error at exactly that path is not an error.

    # Errors
    ``ClaInputError`` when the answer is malformed, carries any other
    ``errors``, or has no ``data`` object.
    """
    doc = _object(_load_json(raw), "GraphQL answer")
    errors = doc.get("errors")
    if errors is not None:
        for entry in _list(errors, "GraphQL errors", MAX_FIELDS):
            error = _object(entry, "GraphQL error")
            if missing is None or error.get("type") != "NOT_FOUND" or error.get("path") != missing:
                raise ClaInputError("GraphQL answer carries errors")
    return _object(doc.get("data"), "GraphQL data")


def parse_issue_event(raw: bytes) -> IssueEvent:
    """Reads an ``issues`` event payload.

    # Arguments
    * ``raw``: the bytes of ``$GITHUB_EVENT_PATH``.

    # Returns
    The action, the issue number and, for ``labeled``, the label added.

    # Errors
    ``ClaInputError`` when the action is not one of ``IssueAction`` or a
    field is missing or malformed.
    """
    doc = _object(_load_json(raw), "event")
    action_name = _string(doc.get("action"), "action")
    try:
        action = IssueAction(action_name)
    except ValueError as err:
        raise ClaInputError("unexpected issues action") from err
    number = _id(_object(doc.get("issue"), "issue").get("number"), "issue number")
    label = None
    if action is IssueAction.LABELED:
        label = _label(_object(doc.get("label"), "label").get("name"))
    return IssueEvent(action=action, number=number, label=label)


def parse_workflow_run(raw: bytes) -> RunHead:
    """Reads a ``workflow_run`` event payload for a pull request run.

    # Arguments
    * ``raw``: the bytes of ``$GITHUB_EVENT_PATH``.

    # Errors
    ``ClaInputError`` when the run was not for a ``pull_request`` event or
    did not succeed, or a field is missing or malformed.
    """
    doc = _object(_load_json(raw), "event")
    run = _object(doc.get("workflow_run"), "workflow run")
    if run.get("conclusion") != "success":
        raise ClaInputError("workflow run did not succeed")
    return parse_run_head(run)


def parse_fields(value: object) -> Fields:
    """Reads the ``issueFields`` connection of the repository.

    # Errors
    ``ClaInputError`` when Priority is missing, is not single select or
    lacks an option for a ``Priority`` level, when Start date is missing or
    is not a date field, or when either name appears twice.
    """
    priority_id: str | None = None
    options: dict[Priority, str] = {}
    start_id: str | None = None
    for entry in _nodes(value, "issue fields", MAX_FIELDS):
        node = _object(entry, "issue field")
        kind = _string(node.get("__typename"), "issue field type")
        if kind not in ("IssueFieldSingleSelect", "IssueFieldDate"):
            # A field type the query selects nothing else of (text, number, ...).
            continue
        name = _string(node.get("name"), "issue field name")
        if name == PRIORITY_FIELD:
            if kind != "IssueFieldSingleSelect" or priority_id is not None:
                raise ClaInputError("Priority is not one single select field")
            priority_id = _node_id(node.get("id"), "Priority id")
            for raw_option in _list(node.get("options"), "Priority options", MAX_FIELDS):
                option = _object(raw_option, "Priority option")
                option_name = _string(option.get("name"), "Priority option name")
                option_id = _node_id(option.get("id"), "Priority option id")
                for level in Priority:
                    if level.value == option_name:
                        if level in options:
                            raise ClaInputError("Priority option appears twice")
                        options[level] = option_id
        elif name == START_FIELD:
            if kind != "IssueFieldDate" or start_id is not None:
                raise ClaInputError("Start date is not one date field")
            start_id = _node_id(node.get("id"), "Start date id")
    if priority_id is None or start_id is None:
        raise ClaInputError("Priority or Start date field missing")
    if set(options) != set(Priority):
        raise ClaInputError("Priority lacks an option")
    return Fields(priority_id=priority_id, options=options, start_id=start_id)


def parse_issue(value: object, fields: Fields) -> Issue:
    """Reads one issue node with its labels and issue field values.

    # Arguments
    * ``value``: the issue object from a GraphQL answer.
    * ``fields``: the fields, to tell Priority and Start date values apart.

    # Errors
    ``ClaInputError`` when a field is missing or malformed, or a field has
    two values.
    """
    node = _object(value, "issue")
    state = node.get("state")
    if state not in ("OPEN", "CLOSED"):
        raise ClaInputError("issue state is unknown")
    labels = frozenset(_label(_object(entry, "label").get("name")) for entry in _nodes(node.get("labels"), "labels", MAX_LABELS))
    priority: PriorityValue | None = None
    start: str | None = None
    seen: set[str] = set()
    by_option = {option: level for level, option in fields.options.items()}
    for entry in _nodes(node.get("issueFieldValues"), "issue field values", MAX_FIELD_VALUES):
        item = _object(entry, "issue field value")
        kind = _string(item.get("__typename"), "issue field value type")
        if kind not in ("IssueFieldSingleSelectValue", "IssueFieldDateValue"):
            continue
        field_id = _node_id(_object(item.get("field"), "issue field value field").get("id"), "issue field value field id")
        if field_id in seen:
            raise ClaInputError("issue field has two values")
        seen.add(field_id)
        if field_id == fields.priority_id:
            if kind != "IssueFieldSingleSelectValue":
                raise ClaInputError("Priority value is not a single select value")
            option_id = _node_id(item.get("optionId"), "Priority value option")
            priority = PriorityValue(level=by_option.get(option_id))
        elif field_id == fields.start_id:
            if kind != "IssueFieldDateValue":
                raise ClaInputError("Start date value is not a date value")
            value = _string(item.get("value"), "Start date value")
            stamp = TIMESTAMP.fullmatch(value)
            start = _date(value if stamp is None else stamp.group(1), "Start date value")
    return Issue(
        id=_node_id(node.get("id"), "issue id"),
        number=_id(node.get("number"), "issue number"),
        open=state == "OPEN",
        labels=labels,
        priority=priority,
        start=start,
    )


def parse_issue_answer(raw: bytes) -> tuple[Fields, Issue | None]:
    """Reads the answer to ``ISSUE_QUERY``.

    # Returns
    The fields and the issue, or ``None`` when the repository has no issue
    with that number (it was transferred or deleted, or is a pull request).

    # Errors
    ``ClaInputError`` when the answer is malformed.
    """
    repo = _object(_graphql_data(raw, ["repository", "issue"]).get("repository"), "repository")
    fields = parse_fields(repo.get("issueFields"))
    issue = repo.get("issue")
    return fields, None if issue is None else parse_issue(issue, fields)


def parse_pull_answer(raw: bytes, head: RunHead) -> tuple[Fields, list[Pull]]:
    """Reads the answer to ``PULL_QUERY`` and keeps the pull requests on ``head``.

    # Arguments
    * ``raw``: the answer's bytes.
    * ``head``: the run's head; a pull request counts only when its head
      commit and head repository are the run's.

    # Errors
    ``ClaInputError`` when the answer is malformed.
    """
    repo = _object(_graphql_data(raw).get("repository"), "repository")
    fields = parse_fields(repo.get("issueFields"))
    pulls: list[Pull] = []
    for entry in _nodes(repo.get("pullRequests"), "pull requests", MAX_PULLS):
        node = _object(entry, "pull request")
        head_repo = node.get("headRepository")
        repo_id = None if head_repo is None else _id(_object(head_repo, "head repository").get("databaseId"), "head repository id")
        sha = _string(node.get("headRefOid"), "pull request head")
        created = TIMESTAMP.fullmatch(_string(node.get("createdAt"), "pull request created"))
        if created is None:
            raise ClaInputError("pull request created is not a timestamp")
        number = _id(node.get("number"), "pull request number")
        closes = [parse_issue(issue, fields) for issue in _nodes(node.get("closingIssuesReferences"), "closing issues", MAX_CLOSING)]
        if sha == head.sha and repo_id == head.repo_id:
            pulls.append(Pull(number=number, opened=_date(created.group(1), "pull request created"), closes=closes))
    return fields, pulls


def explicit_priority(labels: frozenset[str]) -> Priority | None:
    """Returns the most urgent level a ``priority:`` label names, if any."""
    named = [LABEL_PRIORITY[label] for label in labels if label in LABEL_PRIORITY]
    return min(named, key=lambda level: level.rank, default=None)


def fallback_priority(labels: frozenset[str]) -> Priority | None:
    """Returns the most urgent level a ``FALLBACK_RULES`` entry gives ``labels``."""
    matched = [level for required, level in FALLBACK_RULES if required <= labels]
    return min(matched, key=lambda level: level.rank, default=None)


def decide_priority(issue: Issue, added: str | None) -> Priority | None:
    """Returns the Priority to set on ``issue``, or ``None`` to leave it.

    # Arguments
    * ``issue``: the issue as it is now (its labels include ``added``).
    * ``added``: the label the event just added, if any.

    # Returns
    For an open issue: the most urgent ``priority:`` label's level when the
    event added a ``priority:`` label or the Priority is empty; otherwise,
    when the Priority is empty, the ``FALLBACK_RULES`` level. Never the
    level the issue already has.
    """
    if not issue.open:
        return None
    explicit = explicit_priority(issue.labels)
    if explicit is not None and (issue.priority is None or added in LABEL_PRIORITY):
        wanted: Priority | None = explicit
    elif issue.priority is None:
        wanted = fallback_priority(issue.labels)
    else:
        wanted = None
    if wanted is not None and issue.priority is not None and issue.priority.level is wanted:
        return None
    return wanted


def decide_start(issue: Issue, day: str) -> str | None:
    """Returns ``day`` when ``issue`` has no Start date, else ``None``."""
    return day if issue.start is None else None


def issue_change(event: IssueEvent, issue: Issue, today: str) -> Change:
    """Returns what an ``issues`` event writes on ``issue``.

    # Arguments
    * ``event``: the event.
    * ``issue``: the issue as the API reads it now.
    * ``today``: the run's day, ``YYYY-MM-DD`` in UTC, for ``assigned``.
    """
    start = decide_start(issue, today) if event.action is IssueAction.ASSIGNED else None
    return Change(issue=issue, priority=decide_priority(issue, event.label), start=start)


def pull_changes(pulls: list[Pull]) -> list[Change]:
    """Returns the Start dates the pull requests on a head write.

    Each issue gets the day the earliest of those pull requests was opened,
    and only when its Start date is empty.
    """
    earliest: dict[str, tuple[str, Issue]] = {}
    for pull in pulls:
        for issue in pull.closes:
            known = earliest.get(issue.id)
            if known is None or pull.opened < known[0]:
                earliest[issue.id] = (pull.opened, issue)
    changes = [Change(issue=issue, start=decide_start(issue, day)) for day, issue in earliest.values()]
    return [change for change in changes if not change.empty()]


def mutation_input(change: Change, fields: Fields) -> dict[str, object]:
    """Returns the ``setIssueFieldValue`` input that writes ``change``."""
    values: list[dict[str, object]] = []
    if change.priority is not None:
        values.append({"fieldId": fields.priority_id, "singleSelectOptionId": fields.options[change.priority]})
    if change.start is not None:
        values.append({"fieldId": fields.start_id, "dateValue": change.start})
    return {"issueId": change.issue.id, "issueFields": values}


#: The issue field selection both queries share.
FIELDS_SELECTION = """
issueFields(first: 50) {
  nodes {
    __typename
    ... on IssueFieldSingleSelect { id name options { id name } }
    ... on IssueFieldDate { id name }
  }
}
"""

#: The issue selection both queries share.
ISSUE_SELECTION = """
id
number
state
labels(first: 100) { nodes { name } }
issueFieldValues(first: 50) {
  nodes {
    __typename
    ... on IssueFieldSingleSelectValue { optionId field { ... on IssueFieldSingleSelect { id } } }
    ... on IssueFieldDateValue { value field { ... on IssueFieldDate { id } } }
  }
}
"""

#: Reads the fields and one issue.
ISSUE_QUERY = (
    "query($owner: String!, $name: String!, $number: Int!) {"
    " repository(owner: $owner, name: $name) {" + FIELDS_SELECTION + " issue(number: $number) {" + ISSUE_SELECTION + "} } }"
)

#: Reads the fields and the open or merged pull requests on a head branch.
PULL_QUERY = (
    "query($owner: String!, $name: String!, $branch: String!) {"
    " repository(owner: $owner, name: $name) {" + FIELDS_SELECTION + " pullRequests(headRefName: $branch, states: [OPEN, MERGED], first: 20,"
    " orderBy: {field: CREATED_AT, direction: DESC}) { nodes { number createdAt headRefOid"
    " headRepository { databaseId } closingIssuesReferences(first: 25) { nodes {" + ISSUE_SELECTION + "} } } } } }"
)

#: Writes issue field values.
SET_MUTATION = "mutation($input: SetIssueFieldValueInput!) { setIssueFieldValue(input: $input) { issue { id } } }"


class GitHub:
    """The GraphQL calls triage makes, over a ``Transport``."""

    def __init__(self, send: Transport, repository: str) -> None:
        """Wraps ``send`` for ``repository`` (``owner/name``)."""
        #: The function that performs requests.
        self.send = send
        #: The repository's owner and name.
        self.owner, self.name = repository.split("/", 1)

    def graphql(self, query: str, variables: dict[str, object]) -> bytes:
        """Posts one GraphQL request and returns the answer's bytes.

        # Errors
        ``ApiError`` when GitHub answers with anything but HTTP 200.
        """
        status, data = self.send("POST", "graphql", {"query": query, "variables": variables})
        if status != 200:
            raise ApiError(f"POST graphql: HTTP {status}")
        return data

    def issue(self, number: int) -> tuple[Fields, Issue | None]:
        """Reads the fields and issue ``number``."""
        return parse_issue_answer(self.graphql(ISSUE_QUERY, {"owner": self.owner, "name": self.name, "number": number}))

    def pulls(self, head: RunHead) -> tuple[Fields, list[Pull]]:
        """Reads the fields and the pull requests on ``head``."""
        return parse_pull_answer(self.graphql(PULL_QUERY, {"owner": self.owner, "name": self.name, "branch": head.branch}), head)

    def write(self, change: Change, fields: Fields) -> None:
        """Writes ``change``.

        # Errors
        ``ApiError`` or ``ClaInputError`` when GitHub refuses it.
        """
        _graphql_data(self.graphql(SET_MUTATION, {"input": mutation_input(change, fields)}))


def describe(change: Change) -> str:
    """Returns a one-line summary of ``change`` for the log."""
    parts = []
    if change.priority is not None:
        parts.append(f"Priority {change.priority.value}")
    if change.start is not None:
        parts.append(f"Start date {change.start}")
    return f"#{change.issue.number}: " + ", ".join(parts)


def utc_today() -> str:
    """Returns today's date in UTC as ``YYYY-MM-DD``."""
    return datetime.now(timezone.utc).strftime("%Y-%m-%d")


def run(event_name: str, raw: bytes, api: GitHub, today: Callable[[], str] = utc_today) -> list[Change]:
    """Decides and writes the changes for one event.

    # Arguments
    * ``event_name``: ``$GITHUB_EVENT_NAME``.
    * ``raw``: the event payload.
    * ``api``: the GitHub client.
    * ``today``: returns the run's day.

    # Returns
    The changes written.

    # Errors
    ``ClaInputError`` for an event or answer outside the expected shape,
    ``ApiError`` when a request fails.
    """
    if event_name == "issues":
        event = parse_issue_event(raw)
        fields, issue = api.issue(event.number)
        changes = [] if issue is None else [issue_change(event, issue, today())]
    elif event_name == "workflow_run":
        head = parse_workflow_run(raw)
        fields, pulls = api.pulls(head)
        changes = pull_changes(pulls)
    else:
        raise ClaInputError(f"unexpected event {event_name!r}")
    written = []
    for change in changes:
        if change.empty():
            continue
        api.write(change, fields)
        print(f"issue_triage: set {describe(change)}")
        written.append(change)
    if not written:
        print("issue_triage: nothing to set")
    return written


def main(env: dict[str, str]) -> int:
    """Runs triage from the workflow environment.

    # Arguments
    * ``env``: the process environment.

    # Returns
    0 when the event was handled (or the App is not configured), 1 when it
    could not be.
    """
    repository = env.get("GITHUB_REPOSITORY", "")
    if REPOSITORY.fullmatch(repository) is None:
        print("issue_triage: GITHUB_REPOSITORY is not owner/name", file=sys.stderr)
        return 1
    token = env.get("TRIAGE_APP_TOKEN", "")
    if not token:
        print("::warning::issue_triage: the automation App is not configured; nothing set.")
        return 0
    api = GitHub(urllib_transport(token, env.get("GITHUB_API_URL", "https://api.github.com")), repository)
    try:
        with open(env.get("GITHUB_EVENT_PATH", ""), "rb") as handle:
            raw = handle.read(MAX_DOCUMENT_BYTES + 1)
        run(env.get("GITHUB_EVENT_NAME", ""), raw, api)
    except (OSError, ClaInputError, ApiError) as err:
        print(f"issue_triage: {err}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(dict(os.environ)))
