"use strict";

import { shell } from "./shell.js?v=__HA_APP_ASSET_ID__";
import { createAppNavigation, createMetricGroup, createSearchPicker, createSearchToggle, setButtonIcon, createStatusBadge, createStatusFilterGroup, dismissOnBackdrop, setNotice } from "./app-kit.js?v=__HA_KIT_ASSET_ID__";
import { setupEquipment, referenceKey } from "./equipment.js?v=__HA_APP_ASSET_ID__";

const byId = (id) => document.getElementById(id);
const base = new URL(document.baseURI);
const isEmbedded = window.parent !== window;
const isIngress = base.pathname.includes("/api/hassio_ingress/");
let token = "";
let connected = false;
let isOwner = false;
let canManageInstructions = false;
let defaultedDue = false;
let items = [];
let scheduled = new Map();
let selected = null;
let editing = null;
let listGeneration = 0;
let detailGeneration = 0;
let eventsPage = null;
let historyBusyGeneration = null;
let historyRequest = 0;
let editorBusy = false;
let editorIdTouched = false;
let createRequest = null;
let routesReady = false;
let activeRoute = null;
let routeGeneration = 0;
let metadataRowId = 0;
let haRegistry = { status: "not_connected" };
let haTargets = new Map();
let sortedHaTargets;
let haRegistryRequest = null;
let haRegistryLoading = false;
let haRegistryFailed = false;
let editorReferences = [];
const completionRequests = new Map();
const completionBusy = new Set();
const checklistRequests = new Map();
const checklistBusy = new Set();
const deletionRequests = new Map();
const deletionBusy = new Set();

class ApiError extends Error {
  constructor(message, status) {
    super(message);
    this.status = status;
  }
}

function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text !== undefined) node.textContent = text;
  if (className) node.className = className;
  return node;
}

function notice(message, error = false) {
  const target = byId("editor").open && error ? byId("edit-error")
    : byId("detail").open ? byId(error ? "detail-error" : "detail-status") : null;
  if (target) {
    if (target.textContent !== message) target.textContent = message;
    setNotice(byId("notice"), "");
    return;
  }
  setNotice(byId("notice"), message, error ? "error" : "status");
}

function errorMessage(error) {
  if (error instanceof ApiError && error.status === 401)
    return connected
      ? "Your connection needs a valid token. Reload this tab to connect again."
      : "The token was not accepted. Check it and try again.";
  return error instanceof Error
    ? error.message
    : "The request could not be completed.";
}

async function request(path, options = {}) {
  const headers = new Headers(options.headers);
  headers.set("X-Maintenance-Request", "1");
  if (token) headers.set("Authorization", `Bearer ${token}`);
  if (options.body !== undefined && !headers.has("Content-Type"))
    headers.set("Content-Type", "application/json");
  let response;
  try {
    response = await fetch(new URL(path, base), {
      ...options,
      headers,
      credentials: "same-origin",
      cache: "no-store",
    });
  } catch {
    throw new Error(
      "The service could not be reached. Check your connection and try again.",
    );
  }
  return response;
}

async function api(path, options = {}) {
  const response = await request(path, options);
  if (response.status === 204) return null;
  let body;
  try {
    body = await response.json();
  } catch {
    throw new ApiError(
      "The service returned an unreadable response. Refresh to check its current state.",
      response.status,
    );
  }
  if (!response.ok)
    throw new ApiError(
      body.message || `Request failed (${response.status}).`,
      response.status,
    );
  return body;
}

function guarded(action, errorTarget = null) {
  return async (event) => {
    event?.preventDefault();
    try {
      await action(event);
    } catch (error) {
      if (errorTarget) byId(errorTarget).textContent = errorMessage(error);
      else notice(errorMessage(error), true);
    }
  };
}

function today(timeZone) {
  return civilDay(new Date(), timeZone);
}

function civilDay(instant, timeZone) {
  const parts = new Intl.DateTimeFormat("en", {
    timeZone,
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
  }).formatToParts(instant);
  const part = (type) => parts.find((value) => value.type === type).value;
  return `${part("year")}-${part("month")}-${part("day")}`;
}

function dateLabel(value) {
  return new Intl.DateTimeFormat(undefined, {
    month: "short",
    day: "numeric",
    year: "numeric",
    timeZone: "UTC",
  }).format(new Date(`${value}T12:00:00Z`));
}

function timestampLabel(value) {
  return new Intl.DateTimeFormat(undefined, {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(new Date(value));
}

function actorLabel(actor) {
  return actor.kind === "system" ? `${actor.name} (system)` : actor.name;
}

function checklistProgress(steps) {
  return `${steps.filter((step) => step.completion).length} of ${steps.length} steps done`;
}

function itemBusy(item) {
  return completionBusy.has(item.id) || checklistBusy.has(item.id) ||
    deletionBusy.has(item.id);
}

function itemPending(item) {
  return completionRequests.has(item.id) || checklistRequests.has(item.id) ||
    deletionRequests.has(item.id);
}

function dueInfo(item, currentDay) {
  if (item.schedule.kind === "instruction")
    return { label: "Standing instruction", tone: "neutral", days: null };
  const due = item.occurrence.due;
  if (item.status === "completed")
    return { label: "Completed", tone: "success", days: null };
  if (!due) return { label: "No due date", tone: "neutral", days: null };
  const days = Math.round(
    (Date.parse(`${due}T12:00:00Z`) -
      Date.parse(`${currentDay ?? today(item.timezone)}T12:00:00Z`)) /
      86400000,
  );
  if (days < 0)
    return {
      label: `${-days} day${days === -1 ? "" : "s"} overdue`,
      tone: "danger",
      days,
    };
  if (days === 0) return { label: "Due today", tone: "warning", days };
  if (days === 1) return { label: "Due tomorrow", tone: "warning", days };
  if (days <= 14) return { label: `Due in ${days} days`, tone: "warning", days };
  return { label: "Scheduled", tone: "neutral", days };
}

function cadence(schedule) {
  if (schedule.kind === "once") return "One-off";
  if (schedule.kind === "standing") return "Standing task";
  if (schedule.kind === "instruction") return "Standing instruction";
  return (
    "Every " +
    ["years", "months", "days"]
      .filter((unit) => schedule.interval[unit] > 0)
      .map(
        (unit) =>
          `${schedule.interval[unit]} ${schedule.interval[unit] === 1 ? unit.slice(0, -1) : unit}`,
      )
      .join(", ")
  );
}

function itemPath(id) {
  return `items/${encodeURIComponent(id)}`;
}

const taskList = { view: "tasks" };
const equipmentList = { view: "equipment" };
const taskViews = [
  { id: "active", label: "Active", tone: "info" },
  { id: "overdue", label: "Overdue", tone: "danger" },
  { id: "due_soon", label: "Due in 14 days", tone: "warning" },
  { id: "today", label: "Due today" },
  { id: "upcoming", label: "Upcoming" },
  { id: "completed", label: "Completed", tone: "success" },
  { id: "history", label: "History", tone: "neutral" },
  { id: "archived", label: "Archived", tone: "neutral" },
];
let queueFilter = "active";
let queueQuery = "";
const taskRoute = (id, editor) => ({ view: "tasks", filter: queueFilter, query: queueQuery, id, editor });
const equipmentRoute = (kind, id, editor) => ({ view: "equipment", kind, id, editor });
const navigationId = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;

function listScope(filter) {
  return filter === "history" || filter === "archived" ? filter : "current";
}

function routeFor(path) {
  const segments = path.replace(/^\/|\/$/g, "").split("/");
  let queue = taskList;
  if (segments[0] === "tasks" && taskViews.some(({ id }) => id === segments[1])) {
    const [, filter] = segments.splice(0, 2);
    let query = "";
    if (segments[0]?.startsWith("q=")) {
      query = new URLSearchParams(decodeURIComponent(segments.shift())).get("q");
      if (!query || query.length > 200) return null;
    }
    queue = { ...taskList, filter, query };
    if (segments.length === 1 && segments[0] === "new") return { ...queue, editor: "new" };
  }
  const [view, kind, id, edit, ...tail] = segments;
  if (!view && kind === undefined) return queue;
  if (view === "tasks" && kind === "new" && id === undefined) return { ...queue, editor: "new" };
  if (view === "items" && navigationId.test(kind ?? "") && kind.length <= 80 && edit === undefined
    && (id === undefined || id === "edit")) return { ...queue, id: kind, editor: id };
  if (queue !== taskList) return null;
  if (view !== "equipment") return null;
  if (kind === undefined) return equipmentList;
  if (kind === "new" && id === undefined) return equipmentRoute(null, null, "new");
  if (!tail.length && navigationId.test(id ?? "") && id.length <= 80
    && (kind === "unit" || kind === "product")
    && (edit === undefined || (kind === "unit" && edit === "edit"))) return equipmentRoute(kind, id, edit);
  return null;
}

function panelPath(route) {
  if (route.view === "tasks") {
    const filter = route.filter ?? "active";
    const query = route.query ?? "";
    // Keep a search containing slashes inside one valid App Kit path segment.
    const search = query ? "/" + new URLSearchParams({ q: query }).toString().replaceAll("%", "%25") : "";
    const list = filter === "active" && !search ? "" : `/tasks/${filter}${search}`;
    if (route.id) return `${list}/${itemPath(route.id)}${route.editor ? "/edit" : ""}`;
    if (route.editor) return `${list || "/tasks"}/new`;
    return list || "/";
  }
  if (route.editor === "new") return "/equipment/new";
  return `/equipment${route.id ? `/${route.kind}/${encodeURIComponent(route.id)}` : ""}${route.editor ? "/edit" : ""}`;
}

const navigation = createAppNavigation({
  scope: "maintenance", base, parse: routeFor, format: panelPath,
  fallback: (path) => path.startsWith("/equipment") ? equipmentList : taskList,
  readLocal: (url) => {
    if (!url.pathname.startsWith(base.pathname)) return "/";
    const page = url.pathname.slice(base.pathname.length);
    if (!page) return `/${url.hash.slice(1)}`;
    if (!url.hash) return `/${page}`;
    return url.hash === "#edit" ? `/${page.replace(/\/$/, "")}/edit` : "/";
  },
  writeLocal: (path) => {
    const route = routeFor(path);
    if (route.view === "equipment" || path.startsWith("/tasks/"))
      return new URL(`#${path.slice(1)}`, base);
    return new URL(route.id ? itemPath(route.id) + (route.editor ? "#edit" : "") : "", base);
  },
  render: showRoute,
  onHostChange: () => {
    byId("home").href = routeUrl(taskList).href;
    equipment.updateLinks();
    navigation.refreshLinks(byId("history-link").parentElement);
    if (connected) renderList();
  },
});
const { url: routeUrl, go: navigate, backTo: returnTo } = navigation;

function dismissalRoute(route) {
  if (route.view === "equipment")
    return route.editor === "edit" ? equipmentRoute("unit", route.id) : equipmentList;
  return taskRoute(route.editor === "edit" ? route.id : undefined);
}

function dismissRoute() {
  if (activeRoute) returnTo(dismissalRoute(activeRoute));
}

function safeLink(url, label) {
  try {
    const parsed = new URL(url);
    if (
      !["https:", "http:"].includes(parsed.protocol) ||
      parsed.username ||
      parsed.password
    )
      return null;
    const link = element("a", `${label} ↗`);
    link.href = parsed.href;
    link.target = "_blank";
    link.rel = "noopener noreferrer";
    return link;
  } catch {
    return null;
  }
}

function haTarget(reference) {
  return reference.instance_id === haRegistry.instance_id
    ? haTargets.get(`${reference.kind}/${reference.id}`)
    : null;
}

function haRegistryReady() {
  return haRegistry.status === "ready" && !haRegistryFailed && !haRegistryLoading;
}

function haReferenceName(reference) {
  return haTarget(reference)?.name ||
    `${reference.kind === "device" ? "Device" : "Entity"} ${reference.id}`;
}

function haReferenceDescription(reference) {
  if (!haRegistryReady()) return "Home Assistant unavailable";
  if (reference.instance_id !== haRegistry.instance_id)
    return "Another Home Assistant instance";
  const target = haTarget(reference);
  if (!target) return `${reference.kind === "device" ? "Device" : "Entity"} not found`;
  return [target.kind === "device" ? "Device" : target.entity_id,
    target.area?.name, target.disabled ? "Disabled" : null].filter(Boolean).join(" · ");
}

function haReferenceLink(reference) {
  const target = haTarget(reference);
  if (!haRegistryReady() || !target) return null;
  const origin = isIngress ? location.origin : haRegistry.base_url;
  if (!origin) return null;
  let path;
  if (target.kind === "device") {
    path = `/config/devices/device/${encodeURIComponent(target.id)}`;
  } else {
    const params = new URLSearchParams({
      "more-info-entity-id": target.entity_id,
      "more-info-view": target.disabled ? "settings" : "info",
    });
    const route = isIngress && navigation.prefix
      ? routeUrl(activeRoute ?? taskList).pathname
      : "/";
    path = `${route}?${params}`;
  }
  const link = safeLink(new URL(path, origin).href, target.name);
  if (link && isIngress && navigation.prefix) {
    link.addEventListener("click", (event) => {
      if (event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey)
        return;
      event.preventDefault();
      window.parent.postMessage(
        { type: "home-assistant/navigate", path }, location.origin,
      );
    });
  }
  return link;
}

function renderHomeAssistantDetail() {
  const root = byId("linked-home-assistant");
  if (!root || !selected) return;
  root.replaceChildren(element("h3", "Home Assistant"));
  const list = element("ul", undefined, "ha-targets");
  for (const reference of selected.home_assistant || []) {
    const row = element("li");
    const label = element("div");
    label.append(haReferenceLink(reference) || element("span", haReferenceName(reference)),
      element("small", haReferenceDescription(reference)));
    row.append(label);
    list.append(row);
  }
  root.append(list);
}

function renderHomeAssistantEditor() {
  if (!byId("editor").open) return;
  const selectedList = byId("ha-selected");
  selectedList.replaceChildren();
  for (const reference of editorReferences) {
    const row = element("li");
    const label = element("div", haReferenceName(reference));
    label.append(element("small", haReferenceDescription(reference)));
    const remove = element("button", "Remove", "quiet small");
    remove.type = "button";
    remove.setAttribute("aria-label", `Remove link to ${haReferenceName(reference)}`);
    remove.addEventListener("click", () => {
      editorReferences = editorReferences.filter((value) =>
        referenceKey(value) !== referenceKey(reference));
      renderHomeAssistantEditor();
      byId("ha-search").focus();
    });
    row.append(label, remove);
    selectedList.append(row);
  }
  const status = byId("ha-search-status");
  status.textContent = !haRegistryReady()
    ? haRegistryLoading ? "Loading Home Assistant…"
      : haRegistry.reason === "limit_exceeded"
        ? "The Home Assistant registry exceeds the supported size. Existing links are preserved."
        : "Connect the Home Assistant integration to choose devices and entities. Existing links are preserved."
    : editorReferences.length >= 100 ? "100 links. Remove one to add another." : "";
  byId("ha-search").disabled = !haRegistryReady() || editorReferences.length >= 100;
}

// Both editors search the same registry and present identical area and entity metadata.
function homeAssistantOptions(query, selectedKeys) {
  if (!haRegistryReady()) return [];
  const needle = query.toLocaleLowerCase();
  sortedHaTargets ??= [...haRegistry.targets].sort((a, b) => a.name.localeCompare(b.name)
    || a.kind.localeCompare(b.kind) || a.id.localeCompare(b.id));
  const options = [];
  for (const target of sortedHaTargets) {
    const reference = { kind: target.kind, instance_id: haRegistry.instance_id, id: target.id };
    const id = referenceKey(reference);
    if (selectedKeys.has(id)) continue;
    if (![target.name, target.entity_id, target.area?.name].some(value =>
      value?.toLocaleLowerCase().includes(needle))) continue;
    options.push({ id, label: target.name, description: haReferenceDescription(reference), reference });
    if (options.length === 20) break;
  }
  return options;
}

const referencePicker = createSearchPicker(byId("ha-picker"), {
  label: "Matching devices and entities",
  search: query => homeAssistantOptions(query, new Set(editorReferences.map(referenceKey))),
  onSelect: ({id, reference}) => {
    if (!haRegistryReady() || !haTarget(reference) || editorReferences.length >= 100
      || editorReferences.some(value => referenceKey(value) === id)) return;
    editorReferences.push(reference);
    renderHomeAssistantEditor();
  },
});

function loadHomeAssistantRegistry() {
  if (!isOwner) return Promise.resolve(null);
  if (haRegistryRequest) return haRegistryRequest;
  haRegistryLoading = true;
  renderHomeAssistantEditor();
  haRegistryRequest = api("v1/home-assistant/registry").then((registry) => {
    sortedHaTargets = undefined;
    haRegistry = registry;
    haTargets = new Map((registry.targets || []).map((target) =>
      [`${target.kind}/${target.id}`, target]));
    haRegistryFailed = false;
    return registry;
  }).catch(() => {
    haRegistryFailed = true;
    return null;
  }).finally(() => {
    haRegistryRequest = null;
    haRegistryLoading = false;
    renderHomeAssistantEditor();
    renderHomeAssistantDetail();
  });
  return haRegistryRequest;
}

// Location and group often match ("Exterior"); show a shared value once.
function itemPlace(item) {
  return [...new Set([item.location, item.group].filter(Boolean))].join(" / ");
}

navigation.bindLink(byId("history-link"), () => ({view: "tasks", filter: "history"}));
const compact = shell.header.classList.contains("kit-view-bar");
const taskSearch = compact ? createSearchToggle(byId("task-tools"), byId("query"), "Search and filter tasks") : null;
const catalogSearch = compact ? createSearchToggle(byId("equipment-tools"), byId("equipment-search"), "Search and filter equipment") : null;
if (compact) {
  setButtonIcon(byId("add"), "add", "Add task");
  setButtonIcon(byId("add-equipment"), "add", "Add equipment");
  setButtonIcon(byId("refresh"), "refresh", "Refresh maintenance");
  byId("task-tools").append(byId("refresh"));
  byId("queue-title").classList.add("sr-only");
  byId("equipment-title").classList.add("sr-only");
  taskSearch.button.hidden = catalogSearch.button.hidden = true;
  byId("add").before(taskSearch.button, catalogSearch.button);
}
byId("clear-tasks").addEventListener("click", () => {
  void navigate(taskList);
  (taskSearch?.button ?? byId("query")).focus({preventScroll: true});
});
byId("query").addEventListener("keydown", event => {
  if (event.key === "Enter" && !event.isComposing) taskSearch?.setOpen(false);
});

function selectView(filter) {
  notice("");
  taskSearch?.setOpen(false);
  void navigate({ ...taskRoute(), filter });
}
const queueMetrics = createStatusFilterGroup(byId("summary"), {
  label: "Task queue", presentation: "metrics", onSelect: selectView,
});
const taskView = byId("task-view");
for (const { id, label } of taskViews) taskView.add(new Option(label, id));
taskView.addEventListener("change", () => selectView(taskView.value));
const completionMetric = createMetricGroup(byId("completion-metrics"));
let latestSummary;

function renderSummary() {
  if (!latestSummary) return;
  queueMetrics.update(taskViews.slice(0, 3).map(view => ({...view, count: latestSummary[view.id]})), queueFilter);
  taskView.value = queueFilter;
  const scoped = queueFilter !== "active" || Boolean(queueQuery.trim());
  taskSearch?.setActive(scoped);
  const clear = byId("clear-tasks");
  const criteria = [queueFilter !== "active" && taskView.selectedOptions[0].label, queueQuery.trim() && `“${queueQuery.trim()}”`].filter(Boolean);
  clear.hidden = !scoped;
  clear.textContent = criteria.join(" · ") + " ×";
  clear.setAttribute("aria-label", "Clear filters: " + criteria.join(", "));
  byId("history-link").hidden = queueFilter === "history";
  const completed = latestSummary.completed;
  completionMetric.update([{
    id: "events", label: completed === 1 ? "Completion recorded" : "Completions recorded", value: completed,
  }]);
}

function renderList() {
  const query = queueQuery.trim().toLocaleLowerCase();
  const view = queueFilter;
  renderSummary();
  const dates = new Map();
  function dayFor(item) {
    if (!dates.has(item.timezone)) dates.set(item.timezone, today(item.timezone));
    return dates.get(item.timezone);
  }
  const visible = items
    .filter((item) => {
      const matches = [item.name, item.summary, item.location, item.group]
        .filter(Boolean)
        .some((value) => value.toLocaleLowerCase().includes(query));
      const days = dueInfo(item, dayFor(item)).days;
      if (view === "history") return matches && item.last_completion !== null;
      return (
        matches &&
        item.archived === (view === "archived") &&
        (view === "archived" || item.schedule.kind !== "instruction") &&
        (view === "archived" ||
          (view === "completed"
            ? item.status === "completed"
            : item.status === "needs_action")) &&
        (view !== "today" || days === 0) &&
        (view !== "upcoming" || (days !== null && days > 0)) &&
        (view !== "overdue" || (days !== null && days < 0)) &&
        (view !== "due_soon" || (days !== null && days >= 0 && days <= 14))
      );
    })
    .sort((left, right) => {
      if (view === "history" || view === "completed") {
        const leftTime = left.last_completion?.completed_at;
        const rightTime = right.last_completion?.completed_at;
        const order = leftTime && rightTime
          ? Date.parse(rightTime) - Date.parse(leftTime)
          : Number(Boolean(rightTime)) - Number(Boolean(leftTime));
        return order || left.id.localeCompare(right.id);
      }
      return (left.occurrence.due ?? "9999-12-31").localeCompare(
          right.occurrence.due ?? "9999-12-31",
        ) ||
        left.name.localeCompare(right.name) ||
        left.id.localeCompare(right.id);
    });
  const focusedTask = document.activeElement?.dataset?.taskId;
  const root = byId("list");
  root.replaceChildren();
  byId("queue-title").textContent = {
    active: "Task queue",
    overdue: "Overdue",
    today: "Due today",
    upcoming: "Upcoming",
    due_soon: "Due in 14 days",
    completed: "Completed",
    history: "Tasks with completion history",
    archived: "Archived",
  }[view];
  byId("list-status").textContent =
    `${visible.length} ${visible.length === 1 ? "task" : "tasks"}${query ? ` matching “${byId("query").value.trim()}”` : ""} · ${["history", "completed"].includes(view) ? "most recent completion first" : "earliest due first"}`;
  if (!visible.length) {
    const empty = element("div", undefined, "empty-state");
    const title = query
      ? "No matching tasks"
      : view === "today" ? "Nothing due today"
      : view === "upcoming" ? "No upcoming tasks"
      : view === "overdue"
        ? "Nothing overdue"
        : view === "due_soon"
          ? "Nothing due in the next two weeks"
          : view === "archived"
            ? "No archived tasks"
            : view === "history"
              ? "No completions recorded"
              : view === "completed" ? "No completed tasks" : "No active tasks";
    const copy = query
      ? "Try a different task, item name, location, or group."
      : view === "active"
        ? isOwner
          ? "Add a task to start the queue."
          : "Tasks appear here when an owner adds them."
        : "Choose another view.";
    empty.append(element("h2", title), element("p", copy));
    root.append(empty);
  }
  const recent = view === "completed" || view === "history";
  const sections = new Map([
    ["overdue", "Overdue"], ["today", "Today"], ["upcoming", "Coming up"],
    ["unscheduled", "No due date"], ["completed", "Completed"],
    ["history", "Latest completions"], ["archived", "Archived"],
  ].map(([id, label]) => [id, { label, rows: [] }]));
  for (const item of visible) {
    const info = dueInfo(item, dayFor(item));
    const {days} = info;
    const section = recent || view === "archived" ? view : days === null ? "unscheduled"
      : days < 0 ? "overdue" : days === 0 ? "today" : "upcoming";
    sections.get(section).rows.push(itemCard(item, section, info, dayFor(item)));
  }
  for (const [id, {label, rows}] of sections) {
    if (!rows.length) continue;
    const heading = element("h2", label, "kit-group-heading");
    heading.id = `agenda-${id}`;
    root.append(heading, ...rows);
  }
  const instructions = items
    .filter((item) =>
      view === "active" && !item.archived && item.schedule.kind === "instruction" &&
      [item.name, item.summary, item.description, item.location, item.group]
        .filter(Boolean)
        .some((value) => value.toLocaleLowerCase().includes(query)),
    )
    .sort((left, right) => left.summary.localeCompare(right.summary));
  byId("standing-instructions").hidden = !instructions.length;
  byId("instruction-list").replaceChildren(...instructions.map(item => itemCard(item)));
  if (focusedTask) focusQueueItem(focusedTask);
}

function focusQueueItem(id) {
  const target = document.querySelector(`a[data-task-id="${CSS.escape(id)}"]`);
  const disclosure = target?.closest("details");
  if (disclosure) disclosure.open = true;
  (target ?? byId("queue-title")).focus({ preventScroll: true });
}

function taskLink(label, id) {
  return navigation.bindLink(element("a", label), () => taskRoute(id));
}

function taskTitle(item) {
  // A generic service label is not enough to identify the work across rooms.
  const generic = /^(?:(?:annual|monthly|weekly|regular|routine|scheduled) )?(?:maintenance|inspection|service)$/i;
  return item.name && generic.test(item.summary.trim()) ? item.name : item.summary;
}

const monthStamp = new Intl.DateTimeFormat(undefined, { month: "short", timeZone: "UTC" });
const dayStamp = new Intl.DateTimeFormat(undefined, { day: "numeric", timeZone: "UTC" });

function dateStamp(day, currentDay) {
  const date = new Date(`${day}T12:00:00Z`);
  const time = element("time", undefined, "agenda-date");
  time.dateTime = day;
  time.setAttribute("aria-label", dateLabel(day));
  time.append(element("span", monthStamp.format(date)), element("strong", dayStamp.format(date)));
  if (currentDay && day.slice(0, 4) !== currentDay.slice(0, 4))
    time.append(element("span", day.slice(0, 4)));
  return time;
}

function itemCard(item, section, info, currentDay) {
  const instruction = item.schedule.kind === "instruction";
  const recent = section === "history" || section === "completed";
  const title = taskTitle(item);
  const link = taskLink("", item.id);
  link.className = "item-card kit-ledger-row";
  link.dataset.taskId = item.id;
  link.dataset.section = section ?? "instruction";
  const due = item.occurrence.due;
  const completed = recent && item.last_completion?.completed_at;
  let stamp = due;
  if (recent) {
    // Completion is an instant; display the day in the task's timezone.
    stamp = completed ? civilDay(new Date(completed), item.timezone) : null;
  }
  if (stamp) link.append(dateStamp(stamp, currentDay));
  const copy = element("span", undefined, "agenda-copy");
  const heading = element("span", title, "agenda-title");
  heading.id = "task-title-" + item.id;
  link.setAttribute("aria-labelledby", heading.id);
  copy.append(heading);
  const subtitle = title === item.name ? item.summary : item.name;
  const redundant = subtitle && title.toLocaleLowerCase().includes(subtitle.toLocaleLowerCase());
  const secondary = [...new Set([itemPlace(item), !redundant && subtitle]
    .filter(value => value && value !== title))];
  if (secondary.length) copy.append(element("span", secondary.join(" · "), "item-name"));
  const notes = [];
  if (recent) {
    const time = completed && new Date(completed).toLocaleTimeString(undefined, {
      timeStyle: "short", timeZone: item.timezone,
    });
    notes.push(time ? `Last completed at ${time}` : "Completion date unknown");
    if (item.archived) notes.push("Archived");
    else if (item.status === "needs_action" && due) notes.push(`Due ${dateLabel(due)}`);
  } else if (!instruction) {
    if (section === "overdue") notes.push(info.label);
    if (item.occurrence.checklist.length) notes.push(checklistProgress(item.occurrence.checklist));
  }
  for (const note of notes) copy.append(element("span", note, "item-meta"));
  if (instruction && item.description) copy.append(element("span", item.description, "task-description"));
  const descriptors = [];
  if (section) descriptors.push(`agenda-${section}`);
  for (const [index, node] of [...link.children, ...copy.children].entries()) {
    if (node === heading) continue;
    node.id = `task-${item.id}-${index}`;
    descriptors.push(node.id);
  }
  if (descriptors.length) link.setAttribute("aria-describedby", descriptors.join(" "));
  link.append(copy);
  return link;
}

// Resolve dates from the queue already loaded for this session. Do not fan
// out one request per machine or infer service from an unlinked task.
function nextService(units) {
  let date;
  for (const unit of units) {
    for (const id of unit.item_ids ?? []) {
      const due = scheduled.get(id);
      if (due && (!date || due < date)) date = due;
    }
  }
  return date ? `Due ${dateLabel(date)}` : "";
}

async function load() {
  const generation = ++listGeneration;
  const view = queueFilter;
  const archiveFilters = view === "history" ? [false, true] : [view === "archived"];
  byId("refresh").disabled = true;
  byId("list").setAttribute("aria-busy", "true");
  byId("list-status").textContent = "Loading maintenance…";
  try {
    const loadItems = async (archived) => {
      const result = [];
      const cursors = new Set();
      let cursor = null;
      do {
        const params = new URLSearchParams({
          limit: "200",
          archived: String(archived),
        });
        if (cursor) params.set("page_token", cursor);
        const page = await api(`v1/items?${params}`);
        if (generation !== listGeneration) return null;
        result.push(...page.items);
        cursor = page.next_page;
        if (cursor && cursors.has(cursor))
          throw new Error(
            "The service repeated a list page. Refresh to try again.",
          );
        if (cursor) cursors.add(cursor);
      } while (cursor);
      return result;
    };
    const [collections, summary, system] = await Promise.all([
      Promise.all(archiveFilters.map(loadItems)),
      api("v1/summary"),
      api("v1/system"),
    ]);
    if (generation !== listGeneration || collections.some((page) => page === null)) return;
    const latest = new Map();
    for (const item of collections.flat()) {
      const previous = latest.get(item.id);
      if (!previous || item.revision > previous.revision) latest.set(item.id, item);
    }
    items = [...latest.values()];
    if (view !== "archived") {
      scheduled = new Map(items.filter(item => !item.archived && item.status === "needs_action"
        && item.occurrence.due).map(item => [item.id, item.occurrence.due]));
    } else {
      for (const item of items) scheduled.delete(item.id);
    }
    renderSystem(system);
    latestSummary = summary;
    renderList();
    if (selected) renderDetail();
    void loadHomeAssistantRegistry();
  } catch (error) {
    if (generation === listGeneration) {
      byId("list-status").textContent =
        "Maintenance could not be refreshed. The last loaded items may be out of date.";
      throw error;
    }
  } finally {
    if (generation === listGeneration) {
      byId("refresh").disabled = false;
      byId("list").setAttribute("aria-busy", "false");
    }
  }
}

function section(title) {
  const node = element("section", undefined, "detail-section");
  node.append(element("h3", title));
  return node;
}

function action(label, handler, className = "quiet") {
  const button = element("button", label, className);
  button.type = "button";
  button.addEventListener(
    "click",
    guarded(async () => {
      button.disabled = true;
      try {
        await handler();
      } finally {
        button.disabled = false;
      }
    }, "detail-error"),
  );
  return button;
}

function renderChecklist(item) {
  const steps = item.occurrence.checklist;
  const pending = checklistRequests.get(item.id);
  if (!steps.length && !pending) return null;
  const fieldset = element("fieldset", undefined, "occurrence-checklist");
  fieldset.append(element("legend", "Checklist"));
  fieldset.setAttribute("aria-busy", String(checklistBusy.has(item.id)));
  const heading = element("div", undefined, "checklist-progress");
  const progress = element("progress");
  progress.max = Math.max(steps.length, 1);
  progress.value = steps.filter((step) => step.completion).length;
  progress.setAttribute("aria-label", "Checklist progress");
  heading.append(progress, element("p", checklistProgress(steps), "muted"));
  fieldset.append(heading);
  const list = element("ol", undefined, "checklist-steps");
  for (const step of steps) {
    const row = element("li");
    const label = element("label", undefined, "checklist-step");
    const input = element("input");
    input.type = "checkbox";
    input.id = `checklist-${step.id}`;
    input.checked = Boolean(step.completion);
    input.disabled =
      item.archived ||
      item.status === "completed" ||
      itemBusy(item) ||
      itemPending(item);
    const text = element("span", undefined, "checklist-step-text");
    const summary = element("span", step.summary);
    summary.id = `checklist-label-${step.id}`;
    input.setAttribute("aria-labelledby", summary.id);
    text.append(summary);
    if (step.completion) {
      const attribution = element(
        "small",
        `Done by ${actorLabel(step.completion.actor)} · ${timestampLabel(step.completion.completed_at)}`,
      );
      attribution.id = `checklist-attribution-${step.id}`;
      input.setAttribute("aria-describedby", attribution.id);
      text.append(attribution);
    }
    label.append(input, text);
    input.addEventListener(
      "change",
      guarded(
        () => updateChecklist(item, step.id, input.checked),
        "detail-error",
      ),
    );
    row.append(label);
    list.append(row);
  }
  fieldset.append(list);
  if (pending && !checklistBusy.has(item.id)) {
    const box = element("div", undefined, "checklist-pending");
    const changed =
      pending.occurrenceId !== item.occurrence.id ||
      pending.revision !== item.revision;
    box.append(
      element(
        "p",
        changed
          ? "This item changed. Review the current checklist before making another update."
          : "The last step update has not been confirmed. Retry it before changing another step.",
        "muted",
      ),
    );
    const retry = action(
      changed ? "Review updated checklist" : "Retry step update",
      () => updateChecklist(item, pending.stepId, pending.completed),
    );
    retry.id = "retry-checklist";
    box.append(retry);
    fieldset.append(box);
  }
  return fieldset;
}

function checklistHistory(steps) {
  if (!steps.length) return null;
  const details = element("details", undefined, "history-checklist");
  details.append(element("summary", `Checklist · ${checklistProgress(steps)}`));
  const list = element("ul", undefined, "checklist-history");
  for (const step of steps) {
    const row = element("li");
    row.append(
      element("span", step.completion ? "Done" : "Not done", "step-result"),
      element("span", step.summary),
    );
    if (step.completion)
      row.append(
        element(
          "span",
          `${actorLabel(step.completion.actor)} · ${timestampLabel(step.completion.completed_at)}`,
          "step-attribution",
        ),
      );
    list.append(row);
  }
  details.append(list);
  return details;
}

function renderDetail() {
  const item = selected;
  if (!item) return;
  const instruction = item.schedule.kind === "instruction";
  byId("history-title").closest("section").hidden =
    instruction && item.last_completion === null;
  const title = taskTitle(item);
  byId("detail-title").textContent = title;
  byId("detail-location").textContent = itemPlace(item);
  const root = byId("detail-content");
  root.replaceChildren();
  const subtitle = item.name === title ? item.summary : item.name;
  if (subtitle && !title.toLocaleLowerCase().includes(subtitle.toLocaleLowerCase())) root.append(element("p", subtitle, "detail-item-name"));
  if (item.description)
    root.append(element("p", item.description, "task-description"));
  if (instruction) {
    root.append(element(
      "p",
      "Standing instruction · Only the owner can edit or remove it.",
      "muted",
    ));
  } else {
    const timing = element("dl", undefined, "kit-detail-list");
    const due = element("div");
    const date = element("dd", item.archived ? "Schedule paused" : dueInfo(item).label);
    if (item.occurrence.due) {
      const time = element("time", dateLabel(item.occurrence.due));
      time.dateTime = item.occurrence.due;
      date.append(" · ", time, ` · ${item.timezone}`);
    }
    due.append(element("dt", item.archived ? "Archived" : item.status === "completed" ? "Status" : "Next due"), date);
    const interval = element("div");
    interval.append(element("dt", "Schedule"), element("dd", cadence(item.schedule)));
    timing.append(due, interval);
    root.append(timing);
  }
  const checklist = renderChecklist(item);
  if (checklist) root.append(checklist);
  if (item.instructions.length) {
    const instructions = section("Instructions");
    const list = element("ol", undefined, "instructions");
    for (const instruction of item.instructions)
      list.append(element("li", instruction));
    instructions.append(list);
    root.append(instructions);
  }
  if (item.specs.length) {
    const specs = section("Specifications");
    const list = element("dl", undefined, "kit-detail-list");
    for (const spec of item.specs) {
      const row = element("div");
      row.append(element("dt", spec.label), element("dd", spec.value));
      list.append(row);
    }
    specs.append(list);
    root.append(specs);
  }
  if (item.home_assistant?.length) {
    const links = section("Home Assistant");
    links.id = "linked-home-assistant";
    root.append(links);
    renderHomeAssistantDetail();
  }
  if (item.resources.length || item.reorder_url) {
    const references = section("References");
    const links = element("div", undefined, "resources");
    for (const resource of item.resources) {
      const link = safeLink(resource.url, resource.label);
      if (link) links.append(link);
    }
    if (item.reorder_url) {
      const link = safeLink(item.reorder_url, "Reorder");
      if (link) links.append(link);
    }
    references.append(links);
    root.append(references);
  }
  const actions = byId("actions");
  actions.replaceChildren();
  const more = byId("more-task-actions");
  const secondary = byId("secondary-task-actions");
  secondary.replaceChildren();
  const canManage = isOwner && (!instruction || canManageInstructions);
  more.hidden = !canManage;
  if (
    !instruction &&
    !item.archived &&
    (item.status === "needs_action" || completionRequests.has(item.id))
  ) {
    const pending = completionRequests.get(item.id);
    const changed =
      pending &&
      (pending.occurrenceId !== item.occurrence.id ||
        pending.revision !== item.revision);
    const complete = action(
      changed
        ? "Review current occurrence"
        : pending
          ? "Retry completion"
          : "Mark maintenance done",
      () => completeItem(item),
      "",
    );
    complete.disabled = itemBusy(item) || checklistRequests.has(item.id);
    actions.append(complete);
    if (item.occurrence.checklist.some((step) => !step.completion)) {
      actions.append(
        element(
          "p",
          "Complete the maintenance item when ready. Any unfinished steps remain visible in its history.",
          "muted completion-help",
        ),
      );
    }
  }
  const copy = action("Copy link", () => copyItemLink(item));
  if (canManage) {
    secondary.append(copy);
    const edit = action("Edit", () => void navigate(taskRoute(item.id, "edit")));
    edit.disabled = itemBusy(item) || itemPending(item);
    actions.append(edit);
    const archive = action(
      item.archived ? "Restore item" : instruction ? "Remove instruction" : "Archive",
      () => archiveItem(item),
      "quiet",
    );
    archive.disabled = itemBusy(item) || itemPending(item);
    secondary.append(archive);
    if (item.archived) {
      const remove = action(
        deletionRequests.has(item.id)
          ? "Retry permanent deletion"
          : "Delete permanently",
        () => deleteItem(item),
        "quiet delete-action",
      );
      remove.disabled = itemBusy(item) || completionRequests.has(item.id) ||
        checklistRequests.has(item.id);
      secondary.append(remove);
    }
  } else {
    actions.append(copy);
  }
}

async function copyItemLink(item) {
  if ((isEmbedded || isIngress) && !navigation.prefix)
    throw new Error(
      "Open this item from the Home Assistant sidebar before copying its permanent NFC link.",
    );
  const url = routeUrl({ ...taskList, id: item.id });
  try {
    await navigator.clipboard.writeText(url.href);
  } catch {
    throw new Error(
      "Clipboard access is unavailable. Open this item’s link in a browser and copy its address.",
    );
  }
  notice(
    "Item link copied. It contains no API token and can be written to an NFC tag.",
  );
}

async function openDetail(id) {
  const generation = ++detailGeneration;
  byId("detail-error").textContent = "";
  byId("detail-status").textContent = "";
  const item = await api(`v1/items/${encodeURIComponent(id)}`);
  if (generation !== detailGeneration) return;
  if (selected?.id !== item.id) byId("more-task-actions").open = false;
  selected = item;
  eventsPage = null;
  byId("events").replaceChildren();
  byId("more-events").hidden = true;
  byId("events-status").textContent = "Loading history…";
  renderDetail();
  if (isOwner) void equipment.taskEquipment(id);
  if (!byId("detail").open) {
    byId("detail").showModal();
    byId("detail-body").scrollTop = 0;
  }
  void loadHomeAssistantRegistry();
  if (item.schedule.kind !== "instruction" || item.last_completion !== null)
    await loadEvents(generation);
}

function closeDetail() {
  ++detailGeneration;
  equipment.clearTask();
  selected = null;
  byId("detail").close();
}

async function loadEvents(generation = detailGeneration) {
  if (!selected || historyBusyGeneration === generation) return;
  const id = selected.id;
  const params = new URLSearchParams({ limit: "50" });
  if (eventsPage) params.set("page_token", eventsPage);
  historyBusyGeneration = generation;
  const request = ++historyRequest;
  byId("more-events").disabled = true;
  try {
    const page = await api(
      `v1/items/${encodeURIComponent(id)}/events?${params}`,
    );
    if (generation !== detailGeneration || selected?.id !== id) return;
    for (const event of page.items) {
      const row = element("li");
      row.append(
        element("strong", event.actor ? `Completed by ${actorLabel(event.actor)}` : "Completion"),
      );
      if (event.completed_at) {
        const time = element("time", timestampLabel(event.completed_at));
        time.dateTime = event.completed_at;
        row.append(time);
      } else row.append(element("p", "Completion date unknown", "muted"));
      const dates = [
        event.previous_due ? `Previously due ${dateLabel(event.previous_due)}` : null,
        event.next_due ? `Next due ${dateLabel(event.next_due)}` : null,
      ].filter(Boolean);
      if (dates.length) row.append(element("p", dates.join(" · ")));
      const checklist = checklistHistory(event.checklist);
      if (checklist) row.append(checklist);
      byId("events").append(row);
    }
    eventsPage = page.next_page;
    byId("more-events").hidden = !eventsPage;
    byId("more-events").textContent = "Load more history";
    byId("events-status").textContent = byId("events").children.length
      ? ""
      : "No completions recorded yet.";
  } catch (error) {
    if (generation === detailGeneration) {
      byId("events-status").textContent =
        `History unavailable. ${errorMessage(error)}`;
      byId("more-events").hidden = false;
      byId("more-events").textContent = "Retry history";
    }
  } finally {
    if (request === historyRequest) {
      historyBusyGeneration = null;
      byId("more-events").disabled = false;
    }
  }
}

async function completeItem(item) {
  if (itemBusy(item) || checklistRequests.has(item.id)) return;
  let request = completionRequests.get(item.id);
  if (
    request &&
    (request.occurrenceId !== item.occurrence.id ||
      request.revision !== item.revision)
  ) {
    completionRequests.delete(item.id);
    byId("detail-error").textContent =
      "This item changed. Review its current due date before completing it again.";
    renderDetail();
    return;
  }
  if (!request) {
    request = {
      key: crypto.randomUUID(),
      occurrenceId: item.occurrence.id,
      revision: item.revision,
    };
    completionRequests.set(item.id, request);
  }
  completionBusy.add(item.id);
  byId("detail-error").textContent = "";
  renderDetail();
  let updated;
  try {
    updated = await api(`v1/items/${encodeURIComponent(item.id)}/completions`, {
      method: "POST",
      headers: {
        "If-Match": `"${request.revision}"`,
        "Idempotency-Key": request.key,
      },
      body: JSON.stringify({ occurrence_id: request.occurrenceId }),
    });
  } catch (error) {
    if (error instanceof ApiError && [409, 412].includes(error.status)) {
      completionRequests.delete(item.id);
      if (selected?.id === item.id) await openDetail(item.id);
      byId("detail-error").textContent =
        "This item changed or its occurrence was already completed. The latest version is shown. Review it before completing again.";
    } else {
      byId("detail-error").textContent =
        `${errorMessage(error)} If the completion response was lost, Retry completion safely checks the same occurrence.`;
    }
    return;
  } finally {
    completionBusy.delete(item.id);
    if (selected?.id === item.id) renderDetail();
  }
  completionRequests.delete(item.id);
  if (selected?.id === item.id) {
    ++detailGeneration;
    selected = updated;
    renderDetail();
    eventsPage = null;
    byId("events").replaceChildren();
    await loadEvents();
  }
  const result = updated.status === "completed"
    ? `${updated.summary} completed.`
    : updated.occurrence.due
      ? `${updated.summary} recorded. Next due ${dateLabel(updated.occurrence.due)}.`
      : `${updated.summary} recorded.`;
  notice(result);
  await load().catch((error) =>
    notice(
      `Maintenance was recorded, but the queue could not be refreshed. ${errorMessage(error)}`,
      true,
    ),
  );
}

async function updateChecklist(item, stepId, completed) {
  if (itemBusy(item) || item.archived || completionRequests.has(item.id))
    return;
  let request = checklistRequests.get(item.id);
  if (
    request &&
    (request.occurrenceId !== item.occurrence.id ||
      request.revision !== item.revision ||
      request.stepId !== stepId ||
      request.completed !== completed)
  ) {
    checklistRequests.delete(item.id);
    byId("detail-error").textContent =
      "Review the current checklist before making another change.";
    renderDetail();
    return;
  }
  if (!request) {
    request = {
      key: crypto.randomUUID(),
      stepId,
      completed,
      occurrenceId: item.occurrence.id,
      revision: item.revision,
    };
    checklistRequests.set(item.id, request);
  }
  const generation = detailGeneration;
  checklistBusy.add(item.id);
  byId("detail-error").textContent = "";
  byId("detail-status").textContent = "Saving checklist progress…";
  renderDetail();
  let updated;
  try {
    updated = await api(
      `v1/items/${encodeURIComponent(item.id)}/checklist/${encodeURIComponent(request.stepId)}`,
      {
        method: "PUT",
        headers: {
          "If-Match": `"${request.revision}"`,
          "Idempotency-Key": request.key,
        },
        body: JSON.stringify({
          occurrence_id: request.occurrenceId,
          completed: request.completed,
        }),
      },
    );
    checklistRequests.delete(item.id);
    if (selected?.id === item.id) {
      if (
        selected.revision === request.revision &&
        selected.occurrence.id === request.occurrenceId
      )
        selected = updated;
      byId("detail-status").textContent =
        `Checklist progress saved. ${checklistProgress(selected.occurrence.checklist)}.`;
    }
  } catch (error) {
    if (error instanceof ApiError && [404, 409, 412].includes(error.status)) {
      checklistRequests.delete(item.id);
      if (selected?.id === item.id) {
        await openDetail(item.id);
        byId("detail-error").textContent =
          "This item or checklist changed. Review the current occurrence before updating a step again.";
      }
    } else if (selected?.id === item.id) {
      byId("detail-error").textContent =
        `${errorMessage(error)} Retry step update to confirm the original change safely.`;
    }
    if (selected?.id === item.id) byId("detail-status").textContent = "";
  } finally {
    checklistBusy.delete(item.id);
    if (selected?.id === item.id && byId("detail").open) {
      const scroll = byId("detail-body").scrollTop;
      renderDetail();
      byId("detail-body").scrollTop = scroll;
      if (
        generation === detailGeneration &&
        document.activeElement === document.body
      ) {
        const focus = checklistRequests.has(item.id)
          ? byId("retry-checklist")
          : byId(`checklist-${stepId}`);
        focus?.focus({ preventScroll: true });
      }
    }
  }
  if (updated)
    await load().catch((error) =>
      notice(
        `Checklist progress was saved, but the queue could not be refreshed. ${errorMessage(error)}`,
        true,
      ),
    );
}

async function deleteItem(item) {
  if (
    !item.archived || itemBusy(item) || completionRequests.has(item.id) ||
    checklistRequests.has(item.id)
  ) return;
  let revision = deletionRequests.get(item.id);
  if (revision === undefined) {
    if (!window.confirm(`Permanently delete “${item.summary}” and all its completion history? This cannot be undone. Reorder requests will be kept.`)) return;
    revision = item.revision;
    deletionRequests.set(item.id, revision);
  }
  deletionBusy.add(item.id);
  byId("detail-error").textContent = "";
  renderDetail();
  try {
    await api(`v1/items/${encodeURIComponent(item.id)}`, {
      method: "DELETE",
      headers: { "If-Match": `"${revision}"` },
    });
  } catch (error) {
    let message;
    if (error instanceof ApiError && error.status < 500) {
      deletionRequests.delete(item.id);
      if ([409, 412].includes(error.status)) {
        message = "This item changed. Review it before deleting permanently.";
        if (selected?.id === item.id) {
          await openDetail(item.id).catch((refreshError) => {
            message += ` ${errorMessage(refreshError)}`;
          });
        }
      } else message = errorMessage(error);
    } else {
      message = `${errorMessage(error)} Retry permanent deletion to confirm the original request safely.`;
    }
    if (selected?.id === item.id) byId("detail-error").textContent = message;
    else notice(message, true);
    return;
  } finally {
    deletionBusy.delete(item.id);
    if (selected?.id === item.id) renderDetail();
  }
  deletionRequests.delete(item.id);
  if (activeRoute?.view === "tasks" && activeRoute.id === item.id)
    await navigate(taskList, { replace: true });
  items = items.filter((value) => value.id !== item.id);
  renderList();
  notice("Item and completion history permanently deleted.");
  await load().catch((error) =>
    notice(`Item deleted, but the queue could not be refreshed. ${errorMessage(error)}`, true),
  );
}

async function archiveItem(item) {
  if (
    item.schedule.kind === "instruction" && !item.archived &&
    !window.confirm("Remove this standing instruction? You can restore it from Archived.")
  ) return;
  let updated;
  try {
    updated = await api(`v1/items/${encodeURIComponent(item.id)}/archive`, {
      method: item.archived ? "DELETE" : "PUT",
      headers: { "If-Match": `"${item.revision}"` },
    });
  } catch (error) {
    if (error instanceof ApiError && error.status === 412) {
      if (selected?.id === item.id) await openDetail(item.id);
      byId("detail-error").textContent =
        "This item changed. Review the latest version before changing its archive state.";
    } else
      byId("detail-error").textContent =
        `${errorMessage(error)} Refresh the item before retrying to check its current archive state.`;
    return;
  }
  if (selected?.id === item.id) {
    selected =
      updated || (await api(`v1/items/${encodeURIComponent(item.id)}`));
    renderDetail();
  }
  const message = item.schedule.kind === "instruction"
    ? item.archived
      ? "Standing instruction restored."
      : "Standing instruction removed. You can restore it from Archived."
    : item.archived
      ? "Item restored to the maintenance queue."
      : "Item archived. Its history and NFC link are preserved.";
  notice(message);
  await load().catch((error) =>
    notice(
      `The item was ${item.archived ? "restored" : "archived"}, but the queue could not be refreshed. ${errorMessage(error)}`,
      true,
    ),
  );
}

function addMetadataRow(kind, label = "", value = "") {
  const row = element("div", undefined, "metadata-row");
  const rowId = ++metadataRowId;
  for (const [key, title, initial] of [
    ["label", "Label", label],
    ["value", kind === "resource" ? "URL" : "Value", value],
  ]) {
    const field = element("label", title);
    const input = element("input");
    input.id = `metadata-${rowId}-${key}`;
    input.name = `${kind}_${key}`;
    input.value = initial;
    input.required = true;
    input.maxLength = key === "label" ? 100 : kind === "resource" ? 2048 : 500;
    input.type = kind === "resource" && key === "value" ? "url" : "text";
    if (input.type === "url") input.placeholder = "https://";
    field.htmlFor = input.id;
    field.append(input);
    row.append(field);
  }
  const remove = element("button", "×", "quiet");
  remove.type = "button";
  remove.setAttribute(
    "aria-label",
    `Remove ${kind === "resource" ? "reference link" : "specification"}`,
  );
  remove.addEventListener("click", () => {
    row.remove();
    byId(kind === "resource" ? "add-resource" : "add-spec").focus();
  });
  row.append(remove);
  byId(kind === "resource" ? "resource-rows" : "spec-rows").append(row);
  return row;
}

function updateChecklistEditor() {
  const rows = [...byId("checklist-rows").children];
  rows.forEach((row, index) => {
    row.querySelector("label span").textContent = `Step ${index + 1}`;
    for (const direction of ["up", "down"]) {
      const button = row.querySelector(`[data-move="${direction}"]`);
      button.disabled =
        direction === "up" ? index === 0 : index === rows.length - 1;
      button.setAttribute("aria-label", `Move step ${index + 1} ${direction}`);
    }
    row
      .querySelector("[data-remove]")
      .setAttribute("aria-label", `Remove step ${index + 1}`);
  });
  byId("add-checklist-step").disabled = rows.length >= 100;
  byId("checklist-editor-status").textContent = rows.length
    ? `${rows.length} of 100 steps`
    : "No checklist steps yet.";
}

function addChecklistRow(step = { id: crypto.randomUUID(), summary: "" }) {
  if (byId("checklist-rows").children.length >= 100) return null;
  const row = element("div", undefined, "checklist-editor-row");
  row.dataset.stepId = step.id;
  const label = element("label");
  const input = element("input");
  input.id = `edit-checklist-${step.id}`;
  input.name = "checklist_summary";
  input.value = step.summary;
  input.required = true;
  input.maxLength = 200;
  label.htmlFor = input.id;
  label.append(element("span"), input);
  row.append(label);
  for (const [direction, text] of [
    ["up", "↑"],
    ["down", "↓"],
  ]) {
    const button = element("button", text, "quiet");
    button.type = "button";
    button.dataset.move = direction;
    button.addEventListener("click", () => {
      if (direction === "up" && row.previousElementSibling)
        row.previousElementSibling.before(row);
      if (direction === "down" && row.nextElementSibling)
        row.nextElementSibling.after(row);
      updateChecklistEditor();
      input.focus();
    });
    row.append(button);
  }
  const remove = element("button", "×", "quiet");
  remove.type = "button";
  remove.dataset.remove = "true";
  remove.addEventListener("click", () => {
    row.remove();
    updateChecklistEditor();
    byId("add-checklist-step").focus();
  });
  row.append(remove);
  byId("checklist-rows").append(row);
  updateChecklistEditor();
  return row;
}

function openEditor(item = null) {
  if (!isOwner) return;
  editing = item;
  referencePicker.reset();
  editorReferences = [...(item?.home_assistant || [])];
  createRequest = null;
  editorIdTouched = Boolean(item);
  const form = byId("edit-form");
  form.reset();
  byId("edit-title").textContent = item
    ? "Edit task"
    : "Add task";
  byId("save").textContent = item ? "Save changes" : "Add task";
  byId("save").disabled = false;
  byId("edit-error").textContent = "";
  byId("reload-edit").hidden = true;
  byId("spec-rows").replaceChildren();
  byId("resource-rows").replaceChildren();
  byId("checklist-rows").replaceChildren();
  for (const name of [
    "name",
    "summary",
    "description",
    "id",
    "location",
    "group",
    "timezone",
    "reorder_url",
  ])
    form.elements.namedItem(name).value = item?.[name] || "";
  const timezone =
    item?.timezone || Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  form.elements.namedItem("timezone").value = timezone;
  form.elements.namedItem("due").value =
    item?.occurrence.due || "";
  form.elements.namedItem("instructions").value =
    item?.instructions.join("\n") || "";
  form.elements.namedItem("id").disabled = Boolean(item);
  for (const unit of ["years", "months", "days"])
    form.elements.namedItem(unit).value =
      item?.schedule.interval?.[unit] ?? 0;
  byId("schedule-kind").value = item?.schedule.kind ?? "once";
  defaultedDue = false;
  updateScheduleEditor();
  byId("days").setCustomValidity("");
  for (const spec of item?.specs || [])
    addMetadataRow("spec", spec.label, spec.value);
  for (const resource of item?.resources || [])
    addMetadataRow("resource", resource.label, resource.url);
  for (const step of item?.checklist || []) addChecklistRow(step);
  updateChecklistEditor();
  if (!byId("editor").open) byId("editor").showModal();
  byId("ha-picker").open = false;
  renderHomeAssistantEditor();
  void loadHomeAssistantRegistry();
  byId("name").focus();
}

function metadataValues(kind) {
  const root = byId(kind === "resource" ? "resource-rows" : "spec-rows");
  return [...root.children].map((row) => {
    const label = row.querySelector(`[name="${kind}_label"]`).value.trim();
    const value = row.querySelector(`[name="${kind}_value"]`).value.trim();
    if (kind === "resource") {
      if (!safeLink(value, label))
        throw new Error("Reference links must start with https:// or http://.");
      return { label, url: value };
    }
    return { label, value };
  });
}

async function saveItem() {
  if (editorBusy) return;
  const editorRoute = routeGeneration;
  const form = byId("edit-form");
  const value = (name) => form.elements.namedItem(name).value.trim();
  const interval = {
    days: Number(value("days")),
    months: Number(value("months")),
    years: Number(value("years")),
  };
  byId("days").setCustomValidity(
    value("schedule-kind") !== "recurring" ||
      Object.values(interval).some((days) => days > 0)
      ? ""
      : "Choose a repeat interval of at least one day, month, or year.",
  );
  if (!form.reportValidity()) return;
  try {
    today(value("timezone"));
  } catch {
    byId("edit-error").textContent =
      "Enter a valid time zone, such as UTC or the zone reported by your system.";
    return;
  }
  const body = {
    name: value("name"),
    summary: value("summary"),
    description: value("description") || null,
    checklist: value("schedule-kind") === "instruction"
      ? []
      : [...byId("checklist-rows").children].map((row) => ({
          id: row.dataset.stepId,
          summary: row.querySelector("input").value.trim(),
        })),
    location: value("location") || null,
    group: value("group") || null,
    timezone: value("timezone"),
    due: value("schedule-kind") === "instruction" ? null : value("due") || null,
    schedule: value("schedule-kind") === "recurring"
      ? { kind: "recurring", interval } : { kind: value("schedule-kind") },
    instructions: value("instructions")
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean),
    specs: metadataValues("spec"),
    resources: metadataValues("resource"),
    home_assistant: editorReferences,
    reorder_url: value("schedule-kind") === "instruction"
      ? null : value("reorder_url") || null,
  };
  if (body.reorder_url && !safeLink(body.reorder_url, "Reorder")) {
    byId("edit-error").textContent =
      "The reorder link must start with https:// or http://.";
    return;
  }
  if (!editing) body.id = value("id");
  const current = editing;
  const payload = JSON.stringify(body);
  if (!current && createRequest?.payload !== payload)
    createRequest = { payload, key: crypto.randomUUID() };
  editorBusy = true;
  byId("item-fields").disabled = true;
  byId("save").disabled = true;
  byId("close-editor").disabled = true;
  byId("cancel-editor").disabled = true;
  byId("edit-error").textContent = "";
  let updated;
  try {
    updated = await api(
      current ? `v1/items/${encodeURIComponent(current.id)}` : "v1/items",
      {
        method: current ? "PATCH" : "POST",
        headers: current
          ? { "If-Match": `"${current.revision}"` }
          : { "Idempotency-Key": createRequest.key },
        body: payload,
      },
    );
  } catch (error) {
    if (error instanceof ApiError && error.status === 412) {
      byId("edit-error").textContent =
        "This item changed. Your draft is still here. Load the latest version to review its changes before editing again; this replaces your draft.";
      byId("reload-edit").hidden = false;
      byId("save").disabled = true;
    } else byId("edit-error").textContent = errorMessage(error);
    return;
  } finally {
    editorBusy = false;
    byId("item-fields").disabled = false;
    byId("save").disabled = !byId("reload-edit").hidden;
    byId("close-editor").disabled = false;
    byId("cancel-editor").disabled = false;
  }
  createRequest = null;
  const refreshes = [load()];
  if (editorRoute === routeGeneration) {
    if (current) {
      selected = updated;
      renderDetail();
      returnTo(taskRoute(updated.id));
    } else refreshes.push(navigate(taskRoute(updated.id), { replace: true }));
  }
  const results = await Promise.allSettled(refreshes);
  const failure = results.find((result) => result.status === "rejected");
  if (failure)
    notice(
      `Your item was saved, but the display could not be refreshed. ${errorMessage(failure.reason)}`,
      true,
    );
  else notice(current ? "Maintenance item updated." : "Maintenance item added.");
}

function renderInstallation(data) {
  byId("installation-summary").textContent = data.integration_connected
    ? "Home Assistant connected"
    : "Pairing needed";
  const list = byId("installation-checks");
  list.replaceChildren();
  const backupLabels = {
    complete: "Complete",
    app_only: "App data only",
    missing: "Not included",
    outdated: "Out of date",
    unavailable: "Unavailable",
    standalone: "Managed outside Home Assistant",
  };
  for (const [label, value] of [
    ["Home Assistant", data.integration_connected ? "Connected" : "Not paired"],
    ["Backup coverage", backupLabels[data.backup.status] || "Unknown"],
    ["Version", data.version],
  ]) {
    const row = element("li");
    row.append(element("strong", label), element("span", value));
    list.append(row);
  }
  byId("backup-date").textContent = data.backup.last_backup
    ? `Last backup: ${timestampLabel(data.backup.last_backup * 1000)}`
    : "No backup has been recorded by the service.";
}

async function loadInstallation(check = false) {
  byId("check-installation").disabled = true;
  byId("installation-error").textContent = "";
  try {
    renderInstallation(
      await api(
        `v1/installation${check ? "/check" : ""}`,
        check ? { method: "POST" } : {},
      ),
    );
  } catch (error) {
    byId("installation-error").textContent = errorMessage(error);
  } finally {
    byId("check-installation").disabled = false;
  }
}

function renderSystem(system) {
  isOwner = system.credential_role === "owner";
  canManageInstructions = system.can_manage_instructions === true;
  equipment.setManufacturerOptions(system.equipment_manufacturers);
  byId("schedule-kind").querySelector('[value="instruction"]').disabled =
    !canManageInstructions;
  byId("add").hidden = !isOwner || !byId("equipment-view").hidden;
  byId("installation").hidden = !isOwner;
  shell.setVersion(system.version);
  shell.setStatus(system.integration_connected ? "Home Assistant connected" : "Home Assistant not paired", system.integration_connected ? "ok" : "neutral");
  byId("app-footer").hidden = false;
}

async function showRoute(route, opener, retry = false) {
  if (!routesReady || (!retry && activeRoute && panelPath(activeRoute) === panelPath(route))) return;
  const previous = activeRoute;
  activeRoute = route;
  const generation = ++routeGeneration;
  const current = () => generation === routeGeneration;

  if (byId("editor").open && (route.view !== "tasks" || route.editor !== previous?.editor || route.id !== previous?.id)) {
    byId("editor").close();
    editing = null;
  }
  if (route.view !== "tasks" || !route.id || (selected && selected.id !== route.id)) closeDetail();

  try {
    if (route.view === "tasks") {
      const filter = route.filter ?? "active";
      const query = route.query ?? "";
      const reload = listScope(filter) !== listScope(queueFilter);
      const changed = filter !== queueFilter || query !== queueQuery;
      queueFilter = filter;
      queueQuery = query;
      byId("query").value = query;
      if (reload) await load();
      else if (changed) renderList();
      if (!current()) return;
    }
    if (route.view === "equipment" && !isOwner) {
      await navigate(taskList, { replace: true });
      notice("Equipment is available to administrators.", true);
      return;
    }
    const result = await equipment.showRoute(route, opener, current);
    if (!current()) return;
    if (result === "missing") throw new ApiError("Equipment model is unavailable.", 404);
    if (result === "catalog-owned") {
      await navigate(equipmentRoute("unit", route.id), { replace: true });
      byId("equipment-detail-error").textContent = "This equipment is managed by the catalog.";
      return;
    }
    if (route.view === "equipment") return;
    if (previous?.view === "tasks" && previous.id && !route.id && !route.editor)
      focusQueueItem(previous.id);
    if (route.id && selected?.id !== route.id) await openDetail(route.id);
    if (!current() || !route.editor || byId("editor").open) return;
    if (!isOwner || (selected?.schedule.kind === "instruction" && !canManageInstructions)) {
      await navigate(dismissalRoute(route), { replace: true });
      notice("This editor is unavailable for your account.", true);
      return;
    }
    openEditor(route.id ? selected : null);
  } catch (error) {
    if (!current()) return;
    if (route.id && error instanceof ApiError && [403, 404, 410].includes(error.status)) {
      await navigate(route.view === "equipment" ? equipmentList : taskList, { replace: true });
    } else if (route.view === "equipment") byId("retry-equipment").hidden = false;
    if (route.view === "equipment") byId("equipment-error").textContent = errorMessage(error);
    else notice(errorMessage(error), true);
  }
}

async function connect() {
  renderSystem(await api("v1/system"));
  connected = true;
  byId("login").hidden = true;
  byId("dashboard").hidden = false;
  byId("token").value = "";
  notice("");
  await load();
  equipment.connect(isOwner);
  routesReady = true;
  await navigation.restore();
  if (isOwner) await loadInstallation();
}

const equipment = setupEquipment({
  api, request, errorMessage, safeLink,
  taskLink, taskSearch, catalogSearch, nextService,
  routeUrl, navigate, returnTo, dismissRoute,
  retryRoute: () => showRoute(activeRoute, undefined, true),
  renderTasks: renderList,
  homeAssistantLink: haReferenceLink,
  homeAssistantName: haReferenceName,
  homeAssistantOptions,
  loadRegistry: loadHomeAssistantRegistry,
});

byId("login").addEventListener(
  "submit",
  guarded(async () => {
    token = byId("token").value.trim();
    byId("connect").disabled = true;
    try {
      await connect();
    } catch (error) {
      if (!connected) token = "";
      throw error;
    } finally {
      byId("connect").disabled = false;
    }
  }),
);
function updateScheduleEditor() {
  const kind = byId("schedule-kind").value;
  const recurring = kind === "recurring";
  const instruction = kind === "instruction";
  const due = byId("due");
  due.required = recurring;
  due.disabled = instruction;
  due.closest("label").hidden = instruction;
  byId("due-label").textContent = recurring
    ? editing?.schedule.kind === "recurring" && editing.occurrence.due
      ? "Next due date" : "First due date"
    : "Due date (optional)";
  if (recurring && (!due.value || defaultedDue)) {
    try {
      due.value = today(byId("timezone").value.trim());
      defaultedDue = true;
    } catch {
      due.value = "";
    }
  }
  byId("checklist-editor-title").closest("section").hidden = instruction;
  byId("reorder-url").disabled = instruction;
  byId("reorder-url").closest("label").hidden = instruction;
  for (const field of byId("checklist-rows").querySelectorAll("input"))
    field.disabled = instruction;
  byId("interval-fields").hidden = !recurring;
  byId("schedule-help").textContent = {
    once: "Completion closes the task.",
    standing: "Completion starts another undated occurrence.",
    recurring: "Starts on the first due date, then repeats after completion.",
    instruction: "Always visible. No completion or due date. Only the owner can edit or remove it.",
  }[kind];
  for (const unit of ["years", "months", "days"])
    byId(unit).disabled = !recurring;
  byId("days").setCustomValidity("");
}

byId("schedule-kind").addEventListener("change", updateScheduleEditor);
byId("due").addEventListener("input", () => { defaultedDue = false; });
byId("timezone").addEventListener("change", () => {
  if (defaultedDue && byId("schedule-kind").value === "recurring") {
    byId("due").value = "";
    updateScheduleEditor();
  }
});
byId("add").addEventListener("click", () => void navigate(taskRoute(null, "new")));
byId("refresh").addEventListener(
  "click",
  guarded(async () => {
    notice("");
    await load();
  }),
);
byId("query").addEventListener("input", () => {
  void navigate({ ...taskRoute(), query: byId("query").value }, { replace: true });
});
byId("ha-search").addEventListener("keydown", (event) => {
  if (event.key === "Enter") event.preventDefault();
});
byId("ha-picker").addEventListener("toggle", () => {
  if (byId("ha-picker").open) {
    const summary = byId("ha-picker").querySelector("summary");
    const focusSearch = () => {
      if (byId("ha-picker").open && document.activeElement === summary) byId("ha-search").focus();
    };
    if (haRegistryReady()) focusSearch();
    else void loadHomeAssistantRegistry().then(focusSearch);
  }
});
byId("home").addEventListener("click", (event) => {
  if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
  event.preventDefault();
  void navigate(taskList);
});
byId("close-detail").addEventListener("click", dismissRoute);
byId("detail").addEventListener("cancel", (event) => {
  event.preventDefault();
  dismissRoute();
});
byId("more-events").addEventListener("click", () => loadEvents());
function closeEditor() {
  if (!editorBusy) dismissRoute();
}
byId("close-editor").addEventListener("click", closeEditor);
byId("cancel-editor").addEventListener("click", closeEditor);
byId("editor").addEventListener("cancel", (event) => {
  event.preventDefault();
  closeEditor();
});

dismissOnBackdrop(byId("detail"), dismissRoute);
dismissOnBackdrop(byId("editor"), closeEditor);
byId("edit-form").addEventListener("submit", guarded(saveItem, "edit-error"));
byId("reload-edit").addEventListener(
  "click",
  guarded(async () => {
    if (editing)
      openEditor(await api(`v1/items/${encodeURIComponent(editing.id)}`));
  }, "edit-error"),
);
byId("item-id").addEventListener("input", () => {
  editorIdTouched = true;
});
byId("name").addEventListener("input", () => {
  if (!editing && !editorIdTouched)
    byId("item-id").value = byId("name")
      .value.toLowerCase()
      .normalize("NFKD")
      .replace(/[\u0300-\u036f]/g, "")
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-|-$/g, "")
      .slice(0, 80)
      .replace(/-$/, "");
});
for (const unit of ["years", "months", "days"])
  byId(unit).addEventListener("input", () =>
    byId("days").setCustomValidity(""),
  );
byId("add-spec").addEventListener("click", () =>
  addMetadataRow("spec").querySelector("input").focus(),
);
byId("add-resource").addEventListener("click", () =>
  addMetadataRow("resource").querySelector("input").focus(),
);
byId("add-checklist-step").addEventListener("click", () =>
  addChecklistRow()?.querySelector("input").focus(),
);
byId("check-installation").addEventListener("click", () =>
  loadInstallation(true),
);
navigation.start();

connect().catch((error) => {
  if (
    !connected &&
    error instanceof ApiError &&
    [401, 403].includes(error.status)
  ) {
    byId("login").hidden = false;
    byId("token").focus();
  } else notice(errorMessage(error), true);
});
