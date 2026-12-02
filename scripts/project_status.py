#!/usr/bin/env python3
"""Keeps a pull request's **Status** on the organization project in step with it.

The project's built-in workflows move items to Backlog, In progress and Done,
but none of them fires when a draft is marked ready for review or when a pull
request enters or leaves the merge queue. This sets the two statuses they
cannot:

- **In review** for an open pull request that is not a draft and not queued;
- **Queued** for an open pull request in the merge queue;
- **In progress** for an open draft (a pull request converted back to draft).

Closed and merged pull requests are left to the built-in workflows, except
that a pull request found closed or merged right after a run wrote its
status is set to Done, so the run's write never outlasts theirs.

It also sets an open issue's **Priority**, the organization's issue field,
from its labels, so a labeled issue leaves the Triage view without waiting
for a person (``issues`` opened, reopened, labeled or unlabeled):
``security`` or ``fuzz-crash`` make it High, ``bug`` with ``diagnostics``
makes it at least Medium, and a ``priority:high``, ``priority:medium`` or
``priority:low`` label sets that level. The highest level any label implies
wins; an issue none of them covers keeps its Priority, and stays in Triage
while it has none.

And it fills in an issue's **Start date** issue field with the day work on it
starts, when it has none yet: the first time it has an assignee, or the
first time an open pull request names it as an issue it closes. It fills in
the **Target date** issue field with the due date of the issue's milestone,
when the milestone has one and the issue has no Target date yet. A date
already there is never changed.

The issue field writes use the workflow's own token (issues write) and the
REST issue field values API, not the App.

It also archives a release's finished work: when a milestone is closed, every
closed issue and closed or merged pull request in it is archived on the
project (``milestone`` ``closed``). Open items in the milestone stay.

The ``Project status`` workflow runs this on ``workflow_run`` after the
unprivileged ``Project status trigger`` workflow ran for a pull request
(opened, reopened, edited, pushed to, ready for review, converted to draft, entered
or left the merge queue; a push re-runs it so a run whose head moved on is
followed by one for the new head). It takes nothing from the trigger run but the head commit,
branch and repository GitHub records for it, finds the open pull requests on
that head through the REST API, reads each one's current state through
GraphQL and derives the status from that state, so events that arrive late or
out of order still settle on the right status. It never checks out or runs
pull request code.

Everything that parses bytes from GitHub (the event payload and the GraphQL
responses) is sans-IO and fuzzed by ``scripts/tests/test_project_status.py``;
it shares ``cla_check``'s JSON readers and ``maintainer_review``'s event
reader and pull request lookup. Any input outside the expected shape fails
closed: the run fails and the item keeps its status.

Usage (inside the workflow): ``project_status.py`` with ``GITHUB_TOKEN``,
``GITHUB_REPOSITORY``, ``GITHUB_EVENT_NAME`` and ``GITHUB_EVENT_PATH`` set,
plus ``PROJECT_APP_TOKEN``, an automation App token that may read issues and
pull requests and write organization projects, ``PROJECT_OWNER``, the
organization that owns the project, and ``PROJECT_NUMBER``, its number. It
exits 0 when every pull request on the head has its status, every finished
item of a closed milestone is archived, or the issue has the Priority its
labels imply, and 1 otherwise. ``PRIORITY_FIELD_ID`` and ``START_FIELD_ID``
and ``TARGET_FIELD_ID`` are the Priority, Start date and Target date issue
fields' numeric ids; ``issues`` events need all three, pull request runs
the Start date one.
"""

from __future__ import annotations

import datetime
import os
import re
import sys
from dataclasses import dataclass
from enum import Enum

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
    urllib_transport,
)
from maintainer_review import GitHub as ReviewGitHub
from maintainer_review import parse_run_head

#: The project field this sets.
STATUS_FIELD = "Status"

#: A GraphQL global node id, as GitHub issues them.
NODE_ID = re.compile(r"[A-Za-z0-9_=-]{1,100}", re.ASCII)

#: An organization login.
#: The most labels an issue response may list (GitHub's own cap is lower).
MAX_LABELS = 100

#: The most field values an issue's field value list may hold.
MAX_FIELD_VALUES = 100

#: The most closing issues read for one pull request.
MAX_CLOSING_ISSUES = 20

#: A date issue field's value.
ISO_DATE = re.compile(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", re.ASCII)

#: The longest label name GitHub allows.
MAX_LABEL_CHARS = 50

ORG_LOGIN = re.compile(r"[A-Za-z0-9](?:[A-Za-z0-9-]{0,37}[A-Za-z0-9])?", re.ASCII)

#: Longest single-select option name accepted, in characters.
MAX_OPTION_CHARS = 100

#: Most options a Status field may list before the response is refused.
MAX_OPTIONS = 50

#: Items read per page of a milestone's issues or pull requests.
MILESTONE_PAGE = 50

#: Most pages read per kind before the run gives up (5,000 items).
MAX_MILESTONE_PAGES = 100

#: Most project items one issue or pull request may list.
MAX_ITEMS_PER_CONTENT = 20

#: A GraphQL pagination cursor.
CURSOR = re.compile(r"[A-Za-z0-9+/=_:-]{1,200}", re.ASCII)

PULL_QUERY = """
query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) { id state isDraft isInMergeQueue }
  }
}
"""

PROJECT_QUERY = """
query($org: String!, $number: Int!) {
  organization(login: $org) {
    projectV2(number: $number) {
      id
      field(name: "Status") {
        __typename
        ... on ProjectV2SingleSelectField { id options { id name } }
      }
    }
  }
}
"""

CLOSING_QUERY = """
query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      closingIssuesReferences(first: 20) { nodes { number repository { nameWithOwner } } }
    }
  }
}
"""

ADD_ITEM = """
mutation($project: ID!, $content: ID!) {
  addProjectV2ItemById(input: {projectId: $project, contentId: $content}) { item { id } }
}
"""

SET_STATUS = """
mutation($project: ID!, $item: ID!, $field: ID!, $option: String!) {
  updateProjectV2ItemFieldValue(
    input: {projectId: $project, itemId: $item, fieldId: $field, value: {singleSelectOptionId: $option}}
  ) { projectV2Item { id } }
}
"""


#: Reads one page of a milestone's finished issues or pull requests; ``MilestoneList.query`` fills it in.
MILESTONE_QUERY = """
query($owner: String!, $name: String!, $number: Int!, $after: String) {
  repository(owner: $owner, name: $name) {
    milestone(number: $number) {
      %(list)s(first: 50, after: $after, states: %(states)s) {
        pageInfo { hasNextPage endCursor }
        nodes { projectItems(first: 20, includeArchived: false) { nodes { id project { id } } } }
      }
    }
  }
}
"""

ARCHIVE_ITEM = """
mutation($project: ID!, $item: ID!) {
  archiveProjectV2Item(input: {projectId: $project, itemId: $item}) { item { id } }
}
"""


class MilestoneList(Enum):
    """Which of a milestone's connections a page reads."""

    #: Its closed issues.
    ISSUES = "issues"
    #: Its closed and merged pull requests.
    PULL_REQUESTS = "pullRequests"

    @property
    def query(self) -> str:
        """The ``MILESTONE_QUERY`` document for this list."""
        states = "[CLOSED]" if self is MilestoneList.ISSUES else "[CLOSED, MERGED]"
        return MILESTONE_QUERY % {"list": self.value, "states": states}


@dataclass(frozen=True)
class MilestonePage:
    """One page of a milestone's finished issues or pull requests."""

    #: The ids of their unarchived items on the project, in page order.
    items: list[str]
    #: The cursor of the next page, or ``None`` on the last one.
    next_cursor: str | None


class Status(Enum):
    """A Status option this sets, by its name on the project."""

    #: An open draft.
    IN_PROGRESS = "In progress"
    #: An open pull request waiting for review.
    IN_REVIEW = "In review"
    #: An open pull request in the merge queue.
    QUEUED = "Queued"
    #: A pull request that closed or merged while a run was writing its
    #: status, so the run's write does not outlast the built-in workflow's.
    DONE = "Done"


class Priority(Enum):
    """A Priority option this sets, by its name on the issue field, highest first.

    The field also has Urgent, which only people set.
    """

    #: Security surface, broken invariants and fuzzing crashes.
    HIGH = "High"
    #: User-facing bugs and diagnostics regressions.
    MEDIUM = "Medium"
    #: Follow-ups, CI and docs work, and nice-to-haves.
    LOW = "Low"

    @property
    def rank(self) -> int:
        """How urgent the level is; a larger rank wins."""
        match self:
            case Priority.HIGH:
                return 3
            case Priority.MEDIUM:
                return 2
            case Priority.LOW:
                return 1


#: Labels that set a Priority on their own, whoever applied them.
PRIORITY_LABELS = {
    "priority:high": Priority.HIGH,
    "priority:medium": Priority.MEDIUM,
    "priority:low": Priority.LOW,
    "security": Priority.HIGH,
    "fuzz-crash": Priority.HIGH,
}


class IssueState(Enum):
    """An issue's state, as the REST API spells it."""

    #: Open.
    OPEN = "open"
    #: Closed.
    CLOSED = "closed"


@dataclass(frozen=True)
class IssueSnapshot:
    """What decides an issue's Priority, read at the time of the run."""

    #: Open or closed.
    state: IssueState
    #: Its label names.
    labels: frozenset[str]
    #: Whether anyone is assigned to it.
    assigned: bool
    #: Its milestone's due date (``YYYY-MM-DD``), or ``None`` without one.
    due: str | None


@dataclass(frozen=True)
class IssueFields:
    """The numeric ids of the organization issue fields this sets."""

    #: The Priority single-select field.
    priority: int
    #: The Start date field.
    start: int
    #: The Target date field.
    target: int


class PullState(Enum):
    """A pull request's state, from GraphQL's ``PullRequestState``."""

    #: Open.
    OPEN = "OPEN"
    #: Closed without merging.
    CLOSED = "CLOSED"
    #: Merged.
    MERGED = "MERGED"


@dataclass(frozen=True)
class PullSnapshot:
    """What decides a pull request's status, read at the time of the run."""

    #: The pull request's node id, the content id the project adds.
    node_id: str
    #: Open, closed or merged.
    state: PullState
    #: Whether it is a draft.
    draft: bool
    #: Whether it is in the merge queue.
    queued: bool


@dataclass(frozen=True)
class Project:
    """The project and its Status field."""

    #: The project's node id.
    node_id: str
    #: The Status field's node id.
    field_id: str
    #: The field's option ids by option name.
    options: dict[str, str]


def _node_id(value: object, what: str) -> str:
    """Returns ``value`` as a GraphQL node id.

    # Errors
    ``ClaInputError`` when it is not a string of 1 to 100 id characters.
    """
    text = _string(value, what)
    if NODE_ID.fullmatch(text) is None:
        raise ClaInputError(f"{what} is not a node id")
    return text


def _bool(value: object, what: str) -> bool:
    """Returns ``value`` as a JSON boolean, or raises ``ClaInputError`` naming ``what``."""
    if not isinstance(value, bool):
        raise ClaInputError(f"{what} is not a boolean")
    return value


def _data(raw: bytes) -> dict[str, object]:
    """Returns the ``data`` object of a GraphQL response.

    # Errors
    ``ApiError`` when the response lists errors; ``ClaInputError`` when it is
    not a GraphQL response.
    """
    doc = _object(_load_json(raw), "GraphQL response")
    errors = doc.get("errors")
    if errors is not None:
        if not isinstance(errors, list) or not errors:
            raise ClaInputError("GraphQL errors is not a non-empty list")
        first = errors[0]
        message = first.get("message") if isinstance(first, dict) else None
        text = message if isinstance(message, str) and message.isprintable() else "unknown error"
        raise ApiError(f"GraphQL: {text[:200]}")
    return _object(doc.get("data"), "GraphQL data")


def parse_pull(raw: bytes) -> PullSnapshot:
    """Reads the response to ``PULL_QUERY``.

    # Errors
    ``ApiError`` when GraphQL reports errors; ``ClaInputError`` when the
    pull request is missing or a field is malformed.
    """
    repo = _object(_data(raw).get("repository"), "repository")
    pull = _object(repo.get("pullRequest"), "pull request")
    try:
        state = PullState(_string(pull.get("state"), "pull request state"))
    except ValueError as err:
        raise ClaInputError("pull request state is unknown") from err
    return PullSnapshot(
        node_id=_node_id(pull.get("id"), "pull request id"),
        state=state,
        draft=_bool(pull.get("isDraft"), "pull request draft flag"),
        queued=_bool(pull.get("isInMergeQueue"), "pull request queue flag"),
    )


def parse_project(raw: bytes) -> Project:
    """Reads the response to ``PROJECT_QUERY``.

    # Errors
    ``ApiError`` when GraphQL reports errors; ``ClaInputError`` when the
    project or its single-select Status field is missing, an option is
    malformed, or two options share a name.
    """
    org = _object(_data(raw).get("organization"), "organization")
    project = _object(org.get("projectV2"), "project")
    field = _object(project.get("field"), "Status field")
    if field.get("__typename") != "ProjectV2SingleSelectField":
        raise ClaInputError("Status field is not a single-select field")
    raw_options = field.get("options")
    if not isinstance(raw_options, list) or len(raw_options) > MAX_OPTIONS:
        raise ClaInputError("Status options is not a list of options")
    options: dict[str, str] = {}
    for entry in raw_options:
        option = _object(entry, "Status option")
        name = _string(option.get("name"), "Status option name")
        if not 1 <= len(name) <= MAX_OPTION_CHARS or not name.isprintable():
            raise ClaInputError("Status option name is malformed")
        if name in options:
            raise ClaInputError("two Status options share a name")
        options[name] = _string(option.get("id"), "Status option id")
        if not 1 <= len(options[name]) <= MAX_OPTION_CHARS or not options[name].isprintable():
            raise ClaInputError("Status option id is malformed")
    return Project(
        node_id=_node_id(project.get("id"), "project id"),
        field_id=_node_id(field.get("id"), "Status field id"),
        options=options,
    )


def parse_issue(raw: bytes) -> IssueSnapshot:
    """Reads a REST issue (``GET /repos/{owner}/{repo}/issues/{number}``).

    # Errors
    ``ClaInputError`` when it is a pull request, it lists more than
    ``MAX_LABELS`` labels, or a field is malformed.
    """
    issue = _object(_load_json(raw), "issue")
    if issue.get("pull_request") is not None:
        raise ClaInputError("the issue is a pull request")
    try:
        state = IssueState(_string(issue.get("state"), "issue state"))
    except ValueError as err:
        raise ClaInputError("issue state is unknown") from err
    entries = issue.get("labels")
    if not isinstance(entries, list) or len(entries) > MAX_LABELS:
        raise ClaInputError("issue labels is not a list of labels")
    labels: set[str] = set()
    for entry in entries:
        name = _string(_object(entry, "label").get("name"), "label name")
        if not 1 <= len(name) <= MAX_LABEL_CHARS or not name.isprintable():
            raise ClaInputError("label name is malformed")
        labels.add(name)
    assignees = issue.get("assignees")
    if not isinstance(assignees, list):
        raise ClaInputError("issue assignees is not a list")
    due: str | None = None
    milestone = issue.get("milestone")
    if milestone is not None:
        due_on = _object(milestone, "issue milestone").get("due_on")
        if due_on is not None:
            text = _string(due_on, "milestone due date")
            if len(text) > 40 or ISO_DATE.fullmatch(text[:10]) is None or text[10:11] != "T":
                raise ClaInputError("milestone due date is not an ISO 8601 time")
            due = text[:10]
    return IssueSnapshot(state=state, labels=frozenset(labels), assigned=bool(assignees), due=due)


def _field_entry(raw: bytes, field_id: int) -> dict[str, object] | None:
    """Returns field ``field_id``'s entry in an issue's field values, or ``None``.

    # Errors
    ``ClaInputError`` when the list is too long or an entry is malformed.
    """
    entries = _load_json(raw)
    if not isinstance(entries, list) or len(entries) > MAX_FIELD_VALUES:
        raise ClaInputError("field values is not a list of values")
    found: dict[str, object] | None = None
    for entry in entries:
        value = _object(entry, "field value")
        if _id(value.get("issue_field_id"), "issue field id") == field_id:
            found = value
    return found


def parse_field_value(raw: bytes, field_id: int) -> str | None:
    """Reads an issue's field values and returns field ``field_id``'s option name.

    Reads the body of ``GET`` or ``POST`` ``…/issues/{number}/issue-field-values``.

    # Returns
    The selected option's name, or ``None`` when the field has no value.

    # Errors
    ``ClaInputError`` when the list is too long, the field is not a
    single-select field, or an entry is malformed.
    """
    value = _field_entry(raw, field_id)
    if value is None:
        return None
    if value.get("data_type") != "single_select":
        raise ClaInputError("the Priority field is not a single-select field")
    option = value.get("single_select_option")
    if option is None:
        return None
    name = _string(_object(option, "selected option").get("name"), "selected option name")
    if not 1 <= len(name) <= MAX_OPTION_CHARS or not name.isprintable():
        raise ClaInputError("selected option name is malformed")
    return name


def parse_date_value(raw: bytes, field_id: int) -> str | None:
    """Reads an issue's field values and returns date field ``field_id``'s value.

    # Returns
    The date as ``YYYY-MM-DD``, or ``None`` when the field has no value.

    # Errors
    ``ClaInputError`` when the list is too long, the field is not a date
    field, or an entry is malformed.
    """
    value = _field_entry(raw, field_id)
    if value is None:
        return None
    if value.get("data_type") != "date":
        raise ClaInputError("the date field is not a date field")
    date = value.get("value")
    if date is None:
        return None
    text = _string(date, "date value")
    if ISO_DATE.fullmatch(text) is None:
        raise ClaInputError("date value is not YYYY-MM-DD")
    return text


def parse_closing_issues(raw: bytes, repository: str) -> list[int]:
    """Reads the response to ``CLOSING_QUERY``.

    # Returns
    The numbers of the issues in ``repository`` the pull request closes;
    issues in other repositories are left out.

    # Errors
    ``ApiError`` when GraphQL reports errors; ``ClaInputError`` when the
    pull request is missing, the list is too long, or a field is malformed.
    """
    pull = _object(_object(_data(raw).get("repository"), "repository").get("pullRequest"), "pull request")
    nodes = _object(pull.get("closingIssuesReferences"), "closing issues").get("nodes")
    if not isinstance(nodes, list) or len(nodes) > MAX_CLOSING_ISSUES:
        raise ClaInputError("closing issues is not a short list")
    numbers: list[int] = []
    for node in nodes:
        issue = _object(node, "closing issue")
        number = _id(issue.get("number"), "closing issue number")
        repo = _object(issue.get("repository"), "closing issue repository")
        if _string(repo.get("nameWithOwner"), "closing issue repository name").lower() == repository.lower():
            numbers.append(number)
    return numbers


def parse_added_item(raw: bytes) -> str:
    """Reads the response to ``ADD_ITEM`` and returns the item's node id.

    # Errors
    ``ApiError`` when GraphQL reports errors; ``ClaInputError`` when the
    item is missing.
    """
    added = _object(_data(raw).get("addProjectV2ItemById"), "added item")
    return _node_id(_object(added.get("item"), "item").get("id"), "item id")


def parse_set_status(raw: bytes) -> str:
    """Reads the response to ``SET_STATUS`` and returns the item's node id.

    # Errors
    ``ApiError`` when GraphQL reports errors; ``ClaInputError`` when the
    item is missing.
    """
    updated = _object(_data(raw).get("updateProjectV2ItemFieldValue"), "updated item")
    return _node_id(_object(updated.get("projectV2Item"), "item").get("id"), "item id")


def parse_milestone_page(raw: bytes, which: MilestoneList, project_id: str) -> MilestonePage:
    """Reads one connection of the response to ``MILESTONE_QUERY``.

    # Arguments
    * ``raw``: the response body.
    * ``which``: the connection to read.
    * ``project_id``: the project whose items are kept; items on other
      projects are ignored.

    # Errors
    ``ApiError`` when GraphQL reports errors; ``ClaInputError`` when the
    milestone is missing, a page is too long, or a field is malformed.
    """
    milestone = _object(_object(_data(raw).get("repository"), "repository").get("milestone"), "milestone")
    connection = _object(milestone.get(which.value), "milestone connection")
    info = _object(connection.get("pageInfo"), "page info")
    has_next = _bool(info.get("hasNextPage"), "next page flag")
    next_cursor: str | None = None
    if has_next:
        next_cursor = _string(info.get("endCursor"), "end cursor")
        if CURSOR.fullmatch(next_cursor) is None:
            raise ClaInputError("end cursor is malformed")
    nodes = connection.get("nodes")
    if not isinstance(nodes, list) or len(nodes) > MILESTONE_PAGE:
        raise ClaInputError("milestone page is not a list of at most one page")
    items: list[str] = []
    for node in nodes:
        entries = _object(_object(node, "milestone entry").get("projectItems"), "project items").get("nodes")
        if not isinstance(entries, list) or len(entries) > MAX_ITEMS_PER_CONTENT:
            raise ClaInputError("project items is not a short list")
        for entry in entries:
            item = _object(entry, "project item")
            item_id = _node_id(item.get("id"), "item id")
            if _node_id(_object(item.get("project"), "item project").get("id"), "item project id") == project_id:
                items.append(item_id)
    return MilestonePage(items=items, next_cursor=next_cursor)


def parse_archived_item(raw: bytes) -> str:
    """Reads the response to ``ARCHIVE_ITEM`` and returns the item's node id.

    # Errors
    ``ApiError`` when GraphQL reports errors; ``ClaInputError`` when the
    item is missing.
    """
    archived = _object(_data(raw).get("archiveProjectV2Item"), "archived item")
    return _node_id(_object(archived.get("item"), "item").get("id"), "item id")


def parse_milestone_event(raw: bytes) -> int | None:
    """Reads a ``milestone`` event payload.

    # Returns
    The milestone's number when it was closed, ``None`` for other actions.

    # Errors
    ``ClaInputError`` when the payload is malformed.
    """
    payload = _object(_load_json(raw), "event payload")
    action = _string(payload.get("action"), "milestone action")
    number = _id(_object(payload.get("milestone"), "milestone").get("number"), "milestone number")
    return number if action == "closed" else None


def parse_issue_event(raw: bytes) -> int | None:
    """Reads an ``issues`` event payload.

    # Returns
    The issue's number when it was opened, reopened, labeled, unlabeled,
    assigned or milestoned, ``None`` for other actions.

    # Errors
    ``ClaInputError`` when the payload is malformed.
    """
    payload = _object(_load_json(raw), "event payload")
    action = _string(payload.get("action"), "issue action")
    number = _id(_object(payload.get("issue"), "issue").get("number"), "issue number")
    return number if action in ("opened", "reopened", "labeled", "unlabeled", "assigned", "milestoned") else None


def desired_priority(issue: IssueSnapshot) -> Priority | None:
    """Returns the Priority ``issue``'s labels imply, or ``None`` to leave it alone.

    The highest level any label implies wins. A closed issue is left alone.
    """
    if issue.state is IssueState.CLOSED:
        return None
    implied = [PRIORITY_LABELS[label] for label in issue.labels if label in PRIORITY_LABELS]
    if "bug" in issue.labels and "diagnostics" in issue.labels:
        implied.append(Priority.MEDIUM)
    return max(implied, key=lambda level: level.rank, default=None)


def desired_status(pull: PullSnapshot) -> Status | None:
    """Returns the status ``pull`` should have, or ``None`` to leave it alone.

    A closed or merged pull request is the built-in workflows' to move.
    """
    match pull.state:
        case PullState.CLOSED | PullState.MERGED:
            return None
        case PullState.OPEN:
            if pull.queued:
                return Status.QUEUED
            if pull.draft:
                return Status.IN_PROGRESS
            return Status.IN_REVIEW


def parse_event(name: str, raw: bytes) -> RunHead:
    """Reads the ``workflow_run`` event payload.

    # Errors
    ``ClaInputError`` when the event is not a ``workflow_run`` for a pull
    request, or the payload is malformed.
    """
    if name != "workflow_run":
        raise ClaInputError(f"unexpected event {name!r}")
    payload = _object(_load_json(raw), "event payload")
    return parse_run_head(payload.get("workflow_run"))


class GitHub(ReviewGitHub):
    """The REST reads ``maintainer_review`` makes, plus GraphQL through the App token."""

    def __init__(self, send: Transport, repository: str, graphql: Transport) -> None:
        """Wraps ``send`` for REST reads and ``graphql`` for GraphQL calls.

        # Arguments
        * ``send``: performs REST reads with the workflow's token.
        * ``repository``: ``owner/name``.
        * ``graphql``: performs GraphQL calls with the App token.
        """
        super().__init__(send, repository)
        #: ``owner/name`` of this repository.
        self.repository = repository
        #: The function that performs GraphQL calls.
        self.graphql = graphql

    def query(self, text: str, variables: dict[str, object]) -> bytes:
        """Sends one GraphQL document and returns the response body.

        # Errors
        ``ApiError`` when the HTTP status is not 200.
        """
        status, data = self.graphql("POST", "graphql", {"query": text, "variables": variables})
        if status != 200:
            raise ApiError(f"POST graphql: HTTP {status}")
        return data

    def snapshot(self, number: int) -> PullSnapshot:
        """Reads pull request ``number``'s state."""
        owner, name = self.repository.split("/", 1)
        return parse_pull(self.query(PULL_QUERY, {"owner": owner, "name": name, "number": number}))

    def issue(self, number: int) -> IssueSnapshot:
        """Reads issue ``number``'s state and labels."""
        return parse_issue(self.call(f"issues/{number}"))

    def priority(self, number: int, field_id: int) -> str | None:
        """Reads issue ``number``'s Priority option name, or ``None`` when unset."""
        return parse_field_value(self.call(f"issues/{number}/issue-field-values"), field_id)

    def date(self, number: int, field_id: int) -> str | None:
        """Reads issue ``number``'s date field ``field_id``, or ``None`` when unset."""
        return parse_date_value(self.call(f"issues/{number}/issue-field-values"), field_id)

    def set_date(self, number: int, field_id: int, date: str) -> None:
        """Sets issue ``number``'s date field ``field_id`` to ``date`` (``YYYY-MM-DD``).

        # Errors
        ``ApiError`` when GitHub refuses the write; ``ClaInputError`` when
        the response does not show the new value.
        """
        body = {"issue_field_values": [{"field_id": field_id, "value": date}]}
        status, data = self.send("POST", f"{self.base}/issues/{number}/issue-field-values", body)
        if status not in (200, 201):
            raise ApiError(f"POST issue field values: HTTP {status}")
        if parse_date_value(data, field_id) != date:
            raise ClaInputError("the response does not show the new date")

    def closing_issues(self, number: int) -> list[int]:
        """Reads the numbers of this repository's issues pull request ``number`` closes."""
        owner, name = self.repository.split("/", 1)
        raw = self.query(CLOSING_QUERY, {"owner": owner, "name": name, "number": number})
        return parse_closing_issues(raw, self.repository)

    def set_priority(self, number: int, field_id: int, priority: Priority) -> None:
        """Sets issue ``number``'s Priority to ``priority``.

        # Errors
        ``ApiError`` when GitHub refuses the write; ``ClaInputError`` when
        the response does not show the new value.
        """
        body = {"issue_field_values": [{"field_id": field_id, "value": priority.value}]}
        status, data = self.send("POST", f"{self.base}/issues/{number}/issue-field-values", body)
        if status not in (200, 201):
            raise ApiError(f"POST issue field values: HTTP {status}")
        if parse_field_value(data, field_id) != priority.value:
            raise ClaInputError("the response does not show the new Priority")

    def project(self, org: str, number: int) -> Project:
        """Reads project ``number`` of ``org`` and its Status field."""
        return parse_project(self.query(PROJECT_QUERY, {"org": org, "number": number}))

    def set_status(self, project: Project, pull: PullSnapshot, status: Status) -> None:
        """Adds ``pull`` to ``project`` if it is not there yet and sets its Status.

        # Errors
        ``ClaInputError`` when the project has no option named ``status``.
        """
        option = project.options.get(status.value)
        if option is None:
            raise ClaInputError(f"the project has no {status.value!r} Status option")
        item = parse_added_item(self.query(ADD_ITEM, {"project": project.node_id, "content": pull.node_id}))
        parse_set_status(
            self.query(
                SET_STATUS,
                {"project": project.node_id, "item": item, "field": project.field_id, "option": option},
            )
        )


def archive_milestone(api: GitHub, milestone: int, org: str, number: int) -> int:
    """Archives the project items of ``milestone``'s finished issues and pull requests.

    # Returns
    How many items were archived.

    # Errors
    ``ApiError`` or ``ClaInputError`` when a read or write fails, or the
    milestone has more than ``MAX_MILESTONE_PAGES`` pages of either kind.
    """
    project = api.project(org, number)
    owner, name = api.repository.split("/", 1)
    archived = 0
    for which in MilestoneList:
        cursor: str | None = None
        for _ in range(MAX_MILESTONE_PAGES):
            variables: dict[str, object] = {"owner": owner, "name": name, "number": milestone, "after": cursor}
            page = parse_milestone_page(api.query(which.query, variables), which, project.node_id)
            for item in page.items:
                parse_archived_item(api.query(ARCHIVE_ITEM, {"project": project.node_id, "item": item}))
                archived += 1
            cursor = page.next_cursor
            if cursor is None:
                break
        else:
            raise ApiError(f"milestone {milestone} has more than {MAX_MILESTONE_PAGES} pages of {which.value}")
    return archived


def ensure_date(api: GitHub, issue_number: int, field_id: int, date: str) -> bool:
    """Sets issue ``issue_number``'s date field ``field_id`` to ``date`` when it has none.

    # Returns
    Whether it wrote the date.

    # Errors
    ``ApiError`` or ``ClaInputError`` when a read or write fails.
    """
    if api.date(issue_number, field_id) is not None:
        return False
    api.set_date(issue_number, field_id, date)
    return True


def triage_issue(api: GitHub, issue_number: int, fields: IssueFields, today: str) -> Priority | None:
    """Sets issue ``issue_number``'s Priority from its labels, and its dates when they are known.

    Writes only when a value differs, so a run never adds a no-op entry to
    the issue's timeline.

    # Returns
    The Priority its labels imply, or ``None`` when it was left alone.

    # Errors
    ``ApiError`` or ``ClaInputError`` when a read or write fails.
    """
    issue = api.issue(issue_number)
    priority = desired_priority(issue)
    if priority is not None and api.priority(issue_number, fields.priority) != priority.value:
        api.set_priority(issue_number, fields.priority, priority)
    if issue.state is IssueState.OPEN and issue.assigned:
        ensure_date(api, issue_number, fields.start, today)
    if issue.state is IssueState.OPEN and issue.due is not None:
        ensure_date(api, issue_number, fields.target, issue.due)
    return priority


def run(api: GitHub, head: RunHead, org: str, number: int, start_field: int, today: str) -> list[tuple[int, Status | None]]:
    """Sets the status of every open pull request on ``head`` and starts the issues it closes.

    # Returns
    Each pull request number with the status it was given, or ``None`` when
    it was left alone.

    # Errors
    ``ApiError`` or ``ClaInputError`` when a read or write fails.
    """
    results: list[tuple[int, Status | None]] = []
    project: Project | None = None
    for pull_number in api.pulls_on(head.sha, head):
        pull = api.snapshot(pull_number)
        status = desired_status(pull)
        if status is not None:
            project = project or api.project(org, number)
            api.set_status(project, pull, status)
            # The built-in workflow may have set Done between the read and
            # the write; read again so the write cannot leave it In review.
            if api.snapshot(pull_number).state is not PullState.OPEN:
                status = Status.DONE
                api.set_status(project, pull, status)
            for issue in api.closing_issues(pull_number):
                # A closed issue was finished elsewhere; starting it now would be wrong.
                if api.issue(issue).state is IssueState.OPEN:
                    ensure_date(api, issue, start_field, today)
        results.append((pull_number, status))
    return results


def main(env: dict[str, str]) -> int:
    """Runs from the workflow environment.

    # Arguments
    * ``env``: the process environment.

    # Returns
    0 when every pull request on the head has its status, 1 otherwise.
    """
    repository = env.get("GITHUB_REPOSITORY", "")
    if REPOSITORY.fullmatch(repository) is None:
        print("project_status: GITHUB_REPOSITORY is not owner/name", file=sys.stderr)
        return 1
    event_name = env.get("GITHUB_EVENT_NAME", "")
    needed = {"issues": ("PRIORITY_FIELD_ID", "START_FIELD_ID", "TARGET_FIELD_ID"), "milestone": ()}.get(event_name, ("START_FIELD_ID",))
    try:
        ids = {name: _id(int(env.get(name, "")), name) for name in needed}
    except (ValueError, ClaInputError):
        print(f"project_status: {' and '.join(needed)} must be issue field ids", file=sys.stderr)
        return 1
    fields = IssueFields(
        priority=ids.get("PRIORITY_FIELD_ID", 0),
        start=ids.get("START_FIELD_ID", 0),
        target=ids.get("TARGET_FIELD_ID", 0),
    )
    today = datetime.datetime.now(datetime.timezone.utc).date().isoformat()
    org = env.get("PROJECT_OWNER", "")
    if ORG_LOGIN.fullmatch(org) is None:
        print("project_status: PROJECT_OWNER is not an organization login", file=sys.stderr)
        return 1
    try:
        number = _id(int(env.get("PROJECT_NUMBER", "")), "project number")
    except (ValueError, ClaInputError):
        print("project_status: PROJECT_NUMBER is not a project number", file=sys.stderr)
        return 1
    api_url = env.get("GITHUB_API_URL", "https://api.github.com")
    api = GitHub(
        urllib_transport(env.get("GITHUB_TOKEN", ""), api_url),
        repository,
        urllib_transport(env.get("PROJECT_APP_TOKEN", ""), api_url),
    )
    try:
        with open(env.get("GITHUB_EVENT_PATH", ""), "rb") as handle:
            raw = handle.read(MAX_DOCUMENT_BYTES + 1)
        if event_name == "milestone":
            milestone = parse_milestone_event(raw)
        elif event_name == "issues":
            issue = parse_issue_event(raw)
        else:
            head = parse_event(event_name, raw)
    except (OSError, ClaInputError) as err:
        print(f"project_status: cannot read the event: {err}", file=sys.stderr)
        return 1
    try:
        if event_name == "milestone":
            if milestone is not None:
                print(f"milestone {milestone}: archived {archive_milestone(api, milestone, org, number)} items")
            return 0
        if event_name == "issues":
            if issue is not None:
                priority = triage_issue(api, issue, fields, today)
                print(f"issue #{issue}: {priority.value if priority else 'no Priority label, left alone'}")
            return 0
        for pull_number, status in run(api, head, org, number, fields.start, today):
            print(f"#{pull_number}: {status.value if status else 'closed, left to the built-in workflows'}")
    except (ApiError, ClaInputError, OSError) as err:
        print(f"project_status: {err}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(dict(os.environ)))
