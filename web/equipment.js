import { createImageLoader, dismissOnBackdrop, mountNavigation } from "./app-kit.js";

const byId = (id) => document.getElementById(id);
const equipmentPath = (id) => `v1/equipment/${encodeURIComponent(id)}`;
const productPath = (id) => `v1/equipment-products/${encodeURIComponent(id)}`;
const statuses = { installed: "Installed", owned: "Owned", ordered: "Ordered", retired: "Retired" };
const photoEdge = 1024;
const displayDate = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });

function node(tag, text, className) {
  const result = document.createElement(tag);
  if (text !== undefined) result.textContent = text;
  if (className) result.className = className;
  return result;
}

function button(label, click, className = "quiet") {
  const result = node("button", label, className);
  result.type = "button";
  result.addEventListener("click", click);
  return result;
}

function field(label, control) {
  const wrapper = node("label", label);
  wrapper.append(control);
  return wrapper;
}

function input(value, type, max) {
  const control = node("input");
  control.value = value;
  control.type = type;
  control.maxLength = max;
  control.required = true;
  return control;
}

function option(select, value, label) {
  const choice = node("option", label);
  choice.value = value;
  select.append(choice);
}

function section(title) {
  const result = node("section", undefined, "equipment-section");
  result.append(node("h3", title));
  return result;
}

function referenceKey(reference) {
  return `${reference.instance_id}/${reference.kind}/${reference.id}`;
}

function equipmentHash(kind, id) {
  return kind ? `#equipment/${kind}/${encodeURIComponent(id)}` : "#equipment";
}

function equipmentSelection() {
  const path = location.hash.match(/^#equipment(?:\/(product|unit)\/([^/]+))?$/);
  if (!path) return null;
  try { return { kind: path[1], id: path[2] ? decodeURIComponent(path[2]) : null }; }
  catch { return null; }
}

function countLabel(length, noun) {
  return `${length} ${noun}${length === 1 ? "" : "s"}`;
}

function retired(item) {
  return item.catalog_archived || item.status === "retired";
}

function unitStatus(item) {
  return item.catalog_archived ? "Archived" : statuses[item.status];
}

function searchable(item, query) {
  return [item.name, item.location, item.model, item.manufacturer, item.serial, item.category]
    .filter(Boolean).join(" ").toLowerCase().includes(query);
}

function photoReader(request) {
  const cached = new Map();
  const byteLimit = 16 * 1024 * 1024;
  let bytes = 0;
  return async (path, sha, signal) => {
    const previous = cached.get(sha);
    if (previous) {
      cached.delete(sha);
      cached.set(sha, previous);
      return previous;
    }
    const response = await request(`${path}/photo`, { signal });
    if (!response.ok || response.headers.get("content-type") !== "image/png"
      || response.headers.get("etag") !== `"${sha}"`)
      throw new Error("Photo unavailable");
    const blob = await response.blob();
    if (!signal.aborted && blob.size <= byteLimit && !cached.has(sha)) {
      while (bytes + blob.size > byteLimit) {
        const oldest = cached.keys().next().value;
        bytes -= cached.get(oldest).size;
        cached.delete(oldest);
      }
      cached.set(sha, blob);
      bytes += blob.size;
    }
    return blob;
  };
}

async function normalizedPhoto(file) {
  if (file.size > 20 * 1024 * 1024) throw new Error("Choose a photo smaller than 20 MB.");
  let image;
  try { image = await createImageBitmap(file); }
  catch { throw new Error("This photo could not be opened. Choose a JPEG, PNG, or WebP."); }
  try {
    const scale = Math.min(1, photoEdge / Math.max(image.width, image.height));
    const canvas = node("canvas");
    canvas.width = Math.max(1, Math.round(image.width * scale));
    canvas.height = Math.max(1, Math.round(image.height * scale));
    const context = canvas.getContext("2d");
    if (!context) throw new Error("This browser could not prepare the photo.");
    context.drawImage(image, 0, 0, canvas.width, canvas.height);
    return await new Promise((resolve, reject) => canvas.toBlob(
      (blob) => blob ? resolve(blob) : reject(new Error("Could not prepare this photo.")),
      "image/png",
    ));
  } finally {
    image.close();
  }
}

export function setupEquipment({
  api, request, errorMessage, safeLink, openTask, closeTask, renderTasks,
  homeAssistantLink, homeAssistantName, loadRegistry,
}) {
  let records = [];
  let active = "tasks";
  let canBrowse = false;
  let generation = 0;
  let detailGeneration = 0;
  let taskGeneration = 0;
  let record = null;
  let detailOpener = null;
  let editorRecord = null;
  let tasks = new Map();
  let registry = null;
  let editTaskIds = new Set();
  let editReferences = new Map();
  let createAttempt = null;
  let editorBusy = false;
  const readPhoto = photoReader(request);
  const gridPhotos = createImageLoader();
  const detailPhotos = createImageLoader();
  const detail = byId("equipment-detail");
  const editor = byId("equipment-editor");
  const editForm = byId("equipment-edit-form");
  const photoInput = byId("equipment-photo");
  const removePhoto = byId("equipment-photo-remove");

  function photoFrame(item, path, loader, alt, eager = false) {
    const frame = node("div", undefined, "equipment-photo-frame");
    if (!alt) frame.setAttribute("aria-hidden", "true");
    loader.mount(frame, {
      alt, eager,
      source: item.photo_sha256 ? (signal) => readPhoto(path, item.photo_sha256, signal) : null,
      emptyText: "No photo",
      errorText: "Photo unavailable",
    });
    return frame;
  }

  function setHash(hash) {
    const url = new URL(hash, document.baseURI);
    history.replaceState(null, "", url.pathname + url.hash);
  }
  const nav = mountNavigation(byId("maintenance-views"), {
    label: "Maintenance views",
    active: "tasks",
    items: [
      { id: "tasks", label: "Tasks", href: new URL("", document.baseURI).href },
      { id: "equipment", label: "Equipment", href: new URL("#equipment", document.baseURI).href },
    ],
    onNavigate(view, event) {
      event.preventDefault();
      void showView(view, true);
    },
  });

  async function allPages(path, includeProduct = false) {
    const rows = [];
    let cursor = null;
    const seen = new Set();
    do {
      const query = new URLSearchParams({ limit: "100" });
      if (cursor) query.set("page_token", cursor);
      if (includeProduct) query.set("include_product", "true");
      const page = await api(`${path}?${query}`);
      rows.push(...page.items);
      cursor = page.next_page;
      if (cursor && seen.has(cursor)) throw new Error("The service repeated a page. Try again.");
      if (cursor) seen.add(cursor);
    } while (cursor);
    return rows;
  }

  async function showView(view, updateUrl = false) {
    active = view;
    byId("dashboard").hidden = view !== "tasks";
    byId("add").hidden = view !== "tasks";
    byId("equipment-view").hidden = view !== "equipment";
    nav.setActive(view);
    if (updateUrl) {
      setHash(view === "equipment" ? equipmentHash() : "");
    }
    if (view === "equipment") await loadCatalog();
    else gridPhotos.reset();
  }

  async function loadCatalog() {
    const current = ++generation;
    byId("equipment-status").textContent = "Loading equipment…";
    byId("equipment-error").textContent = "";
    byId("equipment-grid").setAttribute("aria-busy", "true");
    byId("retry-equipment").hidden = true;
    try {
      const rows = await allPages("v1/equipment", true);
      if (current !== generation || active !== "equipment") return;
      records = rows;
      populateCategories();
      renderCatalog();
    } catch (error) {
      if (current !== generation) return;
      byId("equipment-status").textContent = records.length ? "Showing the last loaded equipment." : "";
      byId("equipment-error").textContent = errorMessage(error);
      byId("retry-equipment").hidden = false;
    } finally {
      if (current === generation) byId("equipment-grid").setAttribute("aria-busy", "false");
    }
  }

  function populateCategories() {
    const select = byId("equipment-category-filter");
    const selected = select.value;
    const categories = [...new Set(records.map((item) => item.category).filter(Boolean))].sort();
    const suggestions = byId("equipment-categories");
    select.replaceChildren();
    suggestions.replaceChildren();
    option(select, "", "All categories");
    for (const category of categories) {
      option(select, category, category);
      option(suggestions, category, category);
    }
    if (categories.includes(selected)) select.value = selected;
  }

  function renderCatalog() {
    const query = byId("equipment-search").value.trim().toLowerCase();
    const category = byId("equipment-category-filter").value;
    const rows = visibleUnits().filter((item) => !category || item.category === category);
    const products = new Map();
    const cards = [];
    for (const item of rows) {
      if (!item.product) {
        if (searchable(item, query)) cards.push({ item, units: null });
        continue;
      }
      if (!products.has(item.product.id)) products.set(item.product.id, { item: item.product, units: [] });
      products.get(item.product.id).units.push(item);
    }
    for (const card of products.values()) {
      if (searchable(card.item, query) || card.units.some((unit) => searchable(unit, query))) cards.push(card);
    }
    cards.sort((a, b) => a.item.name.localeCompare(b.item.name));
    gridPhotos.reset();
    byId("equipment-grid").replaceChildren(...cards.map(({ item, units }) => {
      const trigger = button("", () => {
        if (units) showProduct(item.id, trigger);
        else void checkedDetail(item.id, trigger);
      }, "equipment-card quiet");
      const meta = units
        ? [item.model === item.name ? null : item.model, countLabel(units.length, "unit")]
        : [item.location, item.model, retired(item) ? unitStatus(item) : null];
      trigger.append(
        photoFrame(item, units ? productPath(item.id) : equipmentPath(item.id), gridPhotos, ""),
        node("span", item.name, "equipment-card-name"),
        node("span", meta.filter(Boolean).join(" · "), "equipment-card-meta"),
      );
      return trigger;
    }));
    const units = cards.reduce((total, card) => total + (card.units?.length ?? 1), 0);
    byId("equipment-status").textContent = cards.length
      ? (units === cards.length && !cards.some((card) => card.units)
        ? countLabel(units, "item")
        : `${countLabel(cards.length, "item")} · ${countLabel(units, "unit")}`)
      : records.length ? "No equipment matches these filters." : "No equipment added yet.";
  }

  function visibleUnits() {
    return byId("equipment-retired").checked ? records : records.filter((item) => !retired(item));
  }

  async function checkedDetail(id, opener) {
    try { await showDetail(id, opener); }
    catch (error) { byId(detail.open ? "equipment-detail-error" : "equipment-error").textContent = errorMessage(error); }
  }

  async function showDetail(id, opener) {
    const current = ++detailGeneration;
    const [data, related] = await Promise.all([
      api(`${equipmentPath(id)}?include_product=true`),
      api(`${equipmentPath(id)}/tasks`),
      loadRegistry(),
    ]);
    if (current !== detailGeneration) return;
    record = data;
    detailOpener = opener;
    byId("equipment-detail-error").textContent = "";
    showEquipment(data, related.items);
    openDetail("unit", id);
  }

  function openDetail(kind, id) {
    setHash(equipmentHash(kind, id));
    const title = byId("equipment-detail-title");
    if (!detail.open) detail.showModal();
    detail.scrollTop = 0;
    title.focus();
  }

  function detailOverview(item, path) {
    const content = byId("equipment-detail-content");
    detailPhotos.reset();
    const overview = node("div", undefined, "equipment-overview");
    const facts = node("div", undefined, "equipment-facts");
    if (item.photo_sha256) {
      overview.classList.add("with-photo");
      overview.append(photoFrame(item, path, detailPhotos, `Photo of ${item.name}`, true));
    }
    overview.append(facts);
    content.replaceChildren(overview);
    return { content, facts };
  }

  function showProduct(id, opener) {
    const all = records.filter((item) => item.product_id === id);
    const product = all[0]?.product;
    if (!product) {
      byId(detail.open ? "equipment-detail-error" : "equipment-error").textContent = "Equipment model is unavailable.";
      return;
    }
    const visible = visibleUnits().filter((item) => item.product_id === id);
    const units = (visible.length ? visible : all).sort((a, b) => a.name.localeCompare(b.name));
    ++detailGeneration;
    record = null;
    detailOpener = opener;
    byId("equipment-detail-error").textContent = "";
    byId("equipment-detail-title").textContent = product.name;
    byId("equipment-place").textContent = [product.category, countLabel(units.length, "unit")].filter(Boolean).join(" · ");
    byId("equipment-back").hidden = true;
    byId("equipment-tasks").hidden = true;
    byId("edit-equipment").hidden = true;
    const { facts } = detailOverview(product, productPath(product.id));
    const list = section("Units");
    list.classList.add("equipment-product-units");
    for (const unit of units) {
      const row = node("div", undefined, "equipment-product-unit");
      row.append(button(unit.name, () => void checkedDetail(unit.id, opener)));
      const meta = [unit.location, unitStatus(unit)].filter(Boolean).join(" · ");
      if (meta) row.append(node("small", meta));
      list.append(row);
    }
    facts.append(list);
    appendFacts(facts, product);
    openDetail("product", id);
  }

  function appendFacts(facts, item) {
    const specs = [
      ["Manufacturer", item.manufacturer], ["Model", item.model], ["Serial number", item.serial],
      ...item.specs.map((spec) => [spec.label, spec.value]),
    ].filter(([, value]) => value);
    const manual = section("Manuals and references");
    const reorder = section("Reorder parts");
    const manualLinks = node("div", undefined, "resources");
    const reorderLinks = node("div", undefined, "resources equipment-reorders");
    if (item.reorder_url) {
      const link = safeLink(item.reorder_url, "Primary replacement");
      if (link) {
        link.setAttribute("aria-label", "Primary replacement (opens in a new tab)");
        reorderLinks.append(link);
      }
    }
    for (const resource of item.resources) {
      const link = safeLink(resource.url, resource.label);
      if (link) {
        link.setAttribute("aria-label", `${resource.label} (opens in a new tab)`);
        (resource.kind === "reorder" ? reorderLinks : manualLinks).append(link);
      }
    }
    for (const [group, links] of [[reorder, reorderLinks], [manual, manualLinks]]) {
      if (links.childElementCount) {
        group.append(links);
        facts.append(group);
      }
    }
    if (specs.length) {
      const fields = node("dl", undefined, "equipment-specs");
      for (const [label, value] of specs) fields.append(node("dt", label), node("dd", value));
      facts.append(fields);
    }
  }

  function showEquipment(item, related) {
    byId("equipment-detail-title").textContent = item.name;
    byId("equipment-place").textContent = [item.location, item.category, unitStatus(item)].filter(Boolean).join(" · ");
    const back = byId("equipment-back");
    back.hidden = !item.product;
    back.textContent = item.product ? `‹ ${item.product.name}` : "";
    const { content, facts } = detailOverview(item, equipmentPath(item.id));
    byId("edit-equipment").hidden = item.catalog_owned;
    byId("equipment-tasks").hidden = false;
    appendFacts(facts, item);
    if (item.catalog_owned) facts.append(node("p", "Synced from the equipment catalog. Edit it in the catalog source.", "muted"));
    if (item.home_assistant.length) {
      const targets = section("Home Assistant references");
      const list = node("ul", undefined, "equipment-link-list");
      for (const reference of item.home_assistant) {
        const row = node("li");
        row.append(homeAssistantLink(reference) || node("span", homeAssistantName(reference)));
        list.append(row);
      }
      targets.append(list);
      content.append(targets);
    }
    const links = byId("equipment-task-links");
    links.replaceChildren();
    if (!related.length) links.append(node("p", "No tasks linked.", "muted"));
    for (const task of related) {
      const entry = node("div", undefined, "equipment-linked-task");
      entry.append(button(task.summary, () => {
        detail.close();
        void openTask(task.id);
      }));
      if (!task.archived && task.occurrence?.due)
        entry.append(node("small", `Due ${displayDate.format(new Date(`${task.occurrence.due}T00:00:00`))}`));
      else if (task.last_completion?.completed_at)
        entry.append(node("small", `Last completed ${displayDate.format(new Date(task.last_completion.completed_at))}`));
      links.append(entry);
    }
  }

  async function taskEquipment(id) {
    const current = ++taskGeneration;
    const target = byId("detail-equipment");
    target.hidden = true;
    target.replaceChildren();
    try {
      const linked = await allPages(`v1/items/${encodeURIComponent(id)}/equipment`);
      if (current !== taskGeneration || !linked.length) return;
      target.append(node("h3", "Equipment"));
      for (const item of linked) target.append(button(item.name, async () => {
        closeTask();
        await showView("equipment", true);
        void checkedDetail(item.id, byId("equipment-title"));
      }));
      target.hidden = false;
    } catch {
      if (current !== taskGeneration) return;
      target.append(node("h3", "Equipment"), node("p", "Equipment links are unavailable.", "muted"));
      target.hidden = false;
    }
  }

  function clearTask() {
    ++taskGeneration;
    byId("detail-equipment").hidden = true;
    byId("detail-equipment").replaceChildren();
  }

  function revision(item) {
    return { "If-Match": `"${item.revision}"` };
  }

  async function editedPhoto(current, file, remove) {
    if (!file) return remove ? null : current;
    const photo = await normalizedPhoto(file);
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", await photo.arrayBuffer()));
    const sha = [...digest].map((byte) => byte.toString(16).padStart(2, "0")).join("");
    if (sha !== current) {
      const result = await request(`v1/equipment-photos/${sha}`, {
        method: "PUT", headers: { "Content-Type": "image/png" }, body: photo,
      });
      if (!result.ok) {
        const problem = await result.json();
        throw new Error(problem.message || "Could not save the photo.");
      }
    }
    return sha;
  }

  function addSpec(spec = { label: "", value: "" }) {
    const row = node("div", undefined, "equipment-editor-row");
    const label = input(spec.label, "text", 100);
    const value = input(spec.value, "text", 500);
    row.append(field("Specification", label), field("Value", value),
      button("Remove", () => row.remove()));
    byId("equipment-spec-rows").append(row);
    return label;
  }

  function addResource(resource = { kind: "manual", label: "", url: "" }) {
    const row = node("div", undefined, "equipment-editor-row equipment-resource-editor");
    const kind = node("select");
    option(kind, "manual", "Manual");
    option(kind, "reorder", "Reorder link");
    option(kind, "reference", "Reference");
    kind.value = resource.kind;
    const label = input(resource.label, "text", 100);
    const url = input(resource.url, "url", 2048);
    row.append(field("Type", kind), field("Link name", label), field("URL", url),
      button("Remove", () => row.remove()));
    byId("equipment-resource-rows").append(row);
    return label;
  }

  function renderTaskPicker() {
    const chosen = byId("equipment-tasks-chosen");
    const choices = byId("equipment-task-choices");
    chosen.replaceChildren(...[...editTaskIds].map((id) => {
      const label = tasks.get(id)?.summary || id;
      return pickRow(label, "Remove", () => {
        editTaskIds.delete(id);
        renderTaskPicker();
      });
    }));
    const query = byId("equipment-task-search").value.trim().toLowerCase();
    const matches = [...tasks.values()].filter((item) => !editTaskIds.has(item.id)
      && `${item.summary} ${item.name}`.toLowerCase().includes(query));
    choices.replaceChildren(...matches.slice(0, 8).map((item) => pickRow(item.summary, "Link", () => {
      editTaskIds.add(item.id);
      renderTaskPicker();
    })));
    if (matches.length > 8) choices.append(node("p", "Search to narrow the results.", "muted"));
  }

  function pickRow(label, action, handle) {
    const row = node("div", undefined, "equipment-pick-row");
    const control = button(action, handle, "quiet small");
    control.setAttribute("aria-label", `${action} ${label}`);
    row.append(node("span", label), control);
    return row;
  }

  function renderReferencePicker() {
    const chosen = byId("equipment-ha-chosen");
    const choices = byId("equipment-ha-choices");
    const candidate = registry?.status === "ready" ? registry : null;
    const targets = new Map((registry?.targets ?? []).map((target) => [
      referenceKey({ kind: target.kind, id: target.id, instance_id: registry.instance_id }), target,
    ]));
    chosen.replaceChildren(...[...editReferences].map(([key, reference]) => pickRow(
      targets.get(key)?.name || `Saved ${reference.kind}`, "Remove", () => {
        editReferences.delete(key);
        renderReferencePicker();
      },
    )));
    if (!candidate) {
      choices.replaceChildren(node("p", "The Home Assistant registry is unavailable. Saved links are kept.", "muted"));
      return;
    }
    const query = byId("equipment-ha-search").value.trim().toLowerCase();
    const matches = [...targets].filter(([key, target]) => !editReferences.has(key)
      && [target.name, target.entity_id].filter(Boolean).join(" ").toLowerCase().includes(query));
    choices.replaceChildren(...matches.slice(0, 8).map(([key, target]) => pickRow(
      [target.name, target.entity_id].filter(Boolean).join(" · "), "Link", () => {
        editReferences.set(key, { kind: target.kind, id: target.id, instance_id: candidate.instance_id });
        renderReferencePicker();
      },
    )));
    if (matches.length > 8) choices.append(node("p", "Search to narrow the results.", "muted"));
  }

  async function openEditor(item = null) {
    editorRecord = item;
    editForm.reset();
    photoInput.disabled = false;
    byId("equipment-photo-label").textContent = item?.photo_sha256 ? "Replace photo" : "Photo";
    byId("equipment-photo-remove-option").hidden = !item?.photo_sha256;
    byId("equipment-edit-title").textContent = item ? "Edit equipment" : "Add equipment";
    byId("equipment-edit-error").textContent = "";
    for (const name of ["name", "location", "category", "manufacturer", "model", "serial", "status", "reorder_url"])
      editForm.elements.namedItem(name).value = item?.[name] ?? "";
    byId("equipment-spec-rows").replaceChildren();
    for (const spec of item?.specs ?? []) addSpec(spec);
    byId("equipment-resource-rows").replaceChildren();
    for (const resource of item?.resources ?? []) addResource(resource);
    for (const group of editForm.querySelectorAll("details")) group.open = false;
    editTaskIds = new Set(item?.item_ids ?? []);
    editReferences = new Map((item?.home_assistant ?? []).map((reference) => [referenceKey(reference), reference]));
    tasks = new Map();
    registry = null;
    renderTaskPicker();
    renderReferencePicker();
    editor.showModal();
    const [taskResult, registryResult] = await Promise.allSettled([
      allPages("v1/items"),
      api("v1/home-assistant/registry"),
    ]);
    if (!editor.open || editorRecord !== item) return;
    if (taskResult.status === "fulfilled") tasks = new Map(taskResult.value.map((task) => [task.id, task]));
    if (registryResult.status === "fulfilled") registry = registryResult.value;
    renderTaskPicker();
    renderReferencePicker();
  }

  async function saveEquipment(event) {
    event.preventDefault();
    if (editorBusy) return;
    const original = editorRecord;
    const data = new FormData(editForm);
    const value = (key) => data.get(key)?.trim() || null;
    const fields = {
      name: value("name"),
      location: value("location"), category: value("category"),
      manufacturer: value("manufacturer"), model: value("model"),
      serial: value("serial"), status: value("status"),
      reorder_url: value("reorder_url"),
      photo_sha256: original?.photo_sha256 ?? null,
      specs: [...byId("equipment-spec-rows").children].map((row) => {
        const [label, value] = row.querySelectorAll("input");
        return { label: label.value.trim(), value: value.value.trim() };
      }),
      resources: [...byId("equipment-resource-rows").children].map((row) => {
        const [label, url] = row.querySelectorAll("input");
        return { kind: row.querySelector("select").value, label: label.value.trim(), url: url.value.trim() };
      }),
      item_ids: [...editTaskIds],
      home_assistant: [...editReferences.values()],
    };
    editorBusy = true;
    byId("save-equipment").disabled = true;
    byId("equipment-edit-error").textContent = "";
    try {
      fields.photo_sha256 = await editedPhoto(fields.photo_sha256, photoInput.files[0], removePhoto.checked);
      const signature = JSON.stringify(fields);
      if (!original && createAttempt?.signature !== signature) {
        const identifier = crypto.randomUUID();
        createAttempt = { signature, id: `equipment-${identifier}`, key: identifier };
      }
      const id = original?.id ?? createAttempt.id;
      const path = original ? equipmentPath(id) : "v1/equipment";
      const headers = original ? revision(original) : { "Idempotency-Key": createAttempt.key };
      await api(path, { method: original ? "PUT" : "POST", headers, body: JSON.stringify({ id, ...fields }) });
      createAttempt = null;
      editor.close();
      await loadCatalog();
      await showDetail(id, detailOpener);
    } catch (error) {
      byId(editor.open ? "equipment-edit-error" : "equipment-error").textContent = errorMessage(error);
    } finally {
      editorBusy = false;
      byId("save-equipment").disabled = false;
    }
  }

  detail.addEventListener("close", () => {
    ++detailGeneration;
    detailPhotos.reset();
    record = null;
    if (equipmentSelection()?.kind) setHash(equipmentHash());
    if (!byId("detail").open) {
      const target = detailOpener?.isConnected ? detailOpener : byId("equipment-title");
      target.focus();
    }
  });
  for (const id of ["close-equipment-editor", "cancel-equipment-editor"])
    byId(id).addEventListener("click", () => { if (!editorBusy) editor.close(); });
  editor.addEventListener("cancel", (event) => { if (editorBusy) event.preventDefault(); });
  dismissOnBackdrop(detail, () => detail.close());
  dismissOnBackdrop(editor, () => { if (!editorBusy) editor.close(); });
  byId("close-equipment-detail").addEventListener("click", () => detail.close());
  byId("equipment-back").addEventListener("click", () => {
    if (record?.product_id) showProduct(record.product_id, detailOpener);
  });
  byId("add-equipment").addEventListener("click", () => void openEditor());
  byId("edit-equipment").addEventListener("click", () => { if (record) void openEditor(record); });
  byId("equipment-task-search").addEventListener("input", renderTaskPicker);
  byId("equipment-ha-search").addEventListener("input", renderReferencePicker);
  for (const id of ["equipment-task-search", "equipment-ha-search"])
    byId(id).addEventListener("keydown", (event) => { if (event.key === "Enter") event.preventDefault(); });
  byId("add-equipment-spec").addEventListener("click", () => addSpec().focus());
  byId("add-equipment-resource").addEventListener("click", () => addResource().focus());
  editForm.addEventListener("submit", saveEquipment);
  removePhoto.addEventListener("change", () => {
    photoInput.disabled = removePhoto.checked;
    if (removePhoto.checked) photoInput.value = "";
  });
  byId("equipment-search").addEventListener("input", renderCatalog);
  byId("equipment-category-filter").addEventListener("change", renderCatalog);
  byId("equipment-retired").addEventListener("change", renderCatalog);
  byId("retry-equipment").addEventListener("click", () => void loadCatalog());
  async function restoreSelection() {
    const selection = equipmentSelection();
    if (!canBrowse || !selection) return;
    await showView("equipment");
    if (selection.kind === "product") showProduct(selection.id, byId("equipment-title"));
    else if (selection.kind === "unit") await checkedDetail(selection.id, byId("equipment-title"));
    else if (detail.open) detail.close();
  }
  window.addEventListener("hashchange", () => void restoreSelection());
  return {
    async connect(admin) {
      canBrowse = admin;
      if (!admin) return;
      byId("maintenance-views").hidden = false;
      await restoreSelection();
    },
    clearTask,
    taskEquipment,
    showTasks() { void showView("tasks", true); renderTasks(); },
  };
}
