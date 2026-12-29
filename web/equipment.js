import { createFilterToolbar, createImageLoader, createSearchPicker, createStatusBadge, dismissOnBackdrop, isPlainNavigationClick, mountNavigation } from "./app-kit.js?v=__HA_KIT_ASSET_ID__";

const byId = (id) => document.getElementById(id);
const equipmentPath = (id) => `v1/equipment/${encodeURIComponent(id)}`;
const productPath = (id) => `v1/equipment-products/${encodeURIComponent(id)}`;
const catalogFilters = ["manufacturer", "location", "category"];
const photoEdge = 1024;
const displayDate = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });

function node(tag, text, className) {
  const result = document.createElement(tag);
  if (text !== undefined) result.textContent = text;
  if (className) result.className = className;
  return result;
}

function locationWarning() {
  const badge = createStatusBadge("Location differs", "warning");
  badge.classList.add("equipment-location-issue");
  return badge;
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

export function referenceKey(reference) {
  return `${reference.instance_id}/${reference.kind}/${reference.id}`;
}

function equipmentHash(kind, id) {
  return kind ? `#equipment/${kind}/${encodeURIComponent(id)}` : "#equipment";
}

const selection = (kind, id, editor) => ({ view: "equipment", kind, id, editor });

function countLabel(length, noun) {
  return `${length} ${noun}${length === 1 ? "" : "s"}`;
}

function textKey(value) {
  return value?.trim().toLowerCase() ?? "";
}

function metadata(title, ...values) {
  const seen = new Set(["", textKey(title)]);
  return values.filter((value) => {
    const key = textKey(value);
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  }).join(" · ");
}

function unitIndex(records) {
  const items = new Map(records.map((item) => [item.id, item]));
  const components = new Map();
  for (const item of records) {
    if (items.has(item.part_of)) {
      if (!components.has(item.part_of)) components.set(item.part_of, []);
      components.get(item.part_of).push(item);
    }
  }
  return { items, components };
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
  api, request, errorMessage, safeLink, taskLink, renderTasks, taskSearch, catalogSearch, nextService,
  routeUrl, navigate, returnTo, dismissRoute, retryRoute,
  homeAssistantLink, homeAssistantName, homeAssistantOptions, loadRegistry,
}) {
  let records = [];
  let unitsById = unitIndex(records);
  let displayedProducts = new Map();
  let renderedCards = new Map();
  let areasByReference = new Map();
  let active = "tasks";
  let shownRoute = null;
  let catalogLoad = null;
  let catalogReady = false;
  let canBrowse = false;
  let generation = 0;
  let detailGeneration = 0;
  let taskGeneration = 0;
  let record = null;
  let detailOpener = null;
  let editorRecord = null;
  let manufacturerOptions = [];
  let tasks = new Map();
  let registry = null;
  let editTaskIds = new Set();
  let editReferences = new Map();
  let createAttempt = null;
  let editorBusy = false;
  const readPhoto = photoReader(request);
  const gridPhotos = createImageLoader();
  const detailPhotos = createImageLoader();
  const grid = byId("equipment-grid");
  const detail = byId("equipment-detail");
  const equipmentRoutes = new WeakMap();
  const editor = byId("equipment-editor");
  const editForm = byId("equipment-edit-form");
  const photoInput = byId("equipment-photo");
  const removePhoto = byId("equipment-photo-remove");

  function ownLocation(item) {
    const areas = new Map();
    for (const reference of item.home_assistant ?? []) {
      const target = areasByReference.get(referenceKey(reference));
      if (!target) continue;
      const { id, name } = target.area;
      const online = target.availability === "online" || areas.get(id)?.online === true;
      areas.set(id, { name, online });
    }
    if (areas.size !== 1) return { name: item.location };
    const { name, online } = areas.values().next().value;
    const differs = online && item.location && textKey(item.location) !== textKey(name);
    return { name, source: "Home Assistant area", differs };
  }

  function updateRegistryLocations(registry) {
    const locations = new Map();
    if (registry?.status === "ready") {
      for (const target of registry.targets ?? []) {
        if (target.area?.id && target.area.name) {
          const key = referenceKey({ instance_id: registry.instance_id, kind: target.kind, id: target.id });
          locations.set(key, target);
        }
      }
    }
    const changed = records.some((item) => (item.home_assistant ?? []).some((reference) => {
      const key = referenceKey(reference);
      const before = areasByReference.get(key);
      const after = locations.get(key);
      return before?.area.id !== after?.area.id || before?.area.name !== after?.area.name
        || (before?.availability === "online") !== (after?.availability === "online");
    }));
    areasByReference = locations;
    return changed;
  }

  function equipmentLocation(item) {
    const local = ownLocation(item);
    const parent = unitsById.items.get(item.part_of);
    if (local.name || !parent) return local;
    const { name } = ownLocation(parent);
    return { name, source: name ? `Inherited from ${parent.name}` : "" };
  }

  function manufacturerChoices(selected) {
    const select = editForm.elements.namedItem("manufacturer");
    select.replaceChildren();
    option(select, "", "Unknown");
    for (const choice of manufacturerOptions) option(select, choice, choice);
    const legacy = editorRecord?.manufacturer;
    if (legacy && !manufacturerOptions.includes(legacy)) option(select, legacy, legacy);
    select.value = selected || "";
  }

  function unitMetadata(item, includeModel = true) {
    return metadata(item.name, equipmentLocation(item).name, includeModel ? item.manufacturer : null,
      includeModel ? item.model : null, item.status === "retired" ? "Retired" : null,
      item.catalog_archived ? "Archived" : null);
  }

  function productLocations(units) {
    const places = [...new Set(units.map((unit) => equipmentLocation(unit).name).filter(Boolean))].sort();
    return places.length > 2 ? countLabel(places.length, "location") : places.join(" · ");
  }

  function photoFrame(sha, path, loader, alt, eager = false) {
    const frame = loader.frame({
      alt, eager,
      source: sha ? (signal) => readPhoto(path, sha, signal) : null,
      emptyText: "No photo",
      errorText: "Photo unavailable",
    });
    frame.className = "equipment-photo-frame";
    if (!alt) frame.setAttribute("aria-hidden", "true");
    return frame;
  }

  const views = byId("maintenance-views");
  const nav = mountNavigation(byId("maintenance-views"), {
    label: "Maintenance views",
    active: "tasks",
    items: [
      { id: "tasks", label: "Tasks", href: routeUrl({ view: "tasks" }).href },
      { id: "equipment", label: "Equipment", href: routeUrl({ view: "equipment" }).href },
    ],
    onNavigate(view, event) {
      event.preventDefault();
      void navigate({ view });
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

  function showView(view) {
    byId("dashboard").hidden = view !== "tasks";
    byId("add").hidden = view !== "tasks" || !canBrowse;
    byId("add-equipment").hidden = view !== "equipment" || !canBrowse;
    byId("equipment-view").hidden = view !== "equipment";
    if (taskSearch) {
      taskSearch.button.hidden = view !== "tasks";
      catalogSearch.button.hidden = view !== "equipment" || !canBrowse;
    }
    nav.setActive(view);
    if (view !== active) {
      active = view;
      if (view === "equipment") {
        if (records.length) renderCatalog();
        catalogLoad = loadCatalog();
      } else {
        gridPhotos.reset();
        grid.replaceChildren();
        renderedCards.clear();
        renderTasks();
      }
    }
    return view === "equipment" ? catalogLoad : null;
  }

  async function loadCatalog() {
    const current = ++generation;
    catalogReady = false;
    byId("equipment-status").textContent = "Loading equipment…";
    byId("equipment-empty").hidden = true;
    byId("equipment-error").textContent = "";
    grid.setAttribute("aria-busy", "true");
    byId("retry-equipment").hidden = true;
    try {
      const [rows, registry] = await Promise.all([allPages("v1/equipment", true), loadRegistry()]);
      if (current !== generation || active !== "equipment") return;
      records = rows;
      catalogReady = true;
      unitsById = unitIndex(records);
      updateRegistryLocations(registry);
      populateFilters();
      renderCatalog();
    } catch (error) {
      if (current !== generation) return;
      byId("equipment-status").textContent = records.length ? "Showing the last loaded equipment." : "";
      byId("equipment-error").textContent = errorMessage(error);
      byId("retry-equipment").hidden = false;
    } finally {
      if (current === generation) grid.setAttribute("aria-busy", "false");
    }
  }

  function populateFilters() {
    for (const field of catalogFilters) {
      const select = byId(`equipment-${field}-filter`);
      const selected = select.value;
      const values = new Map();
      for (const item of records) {
        const value = field === "location" ? equipmentLocation(item).name : item[field];
        const key = textKey(value);
        if (key && !values.has(key)) values.set(key, value);
      }
      const sorted = [...values].sort((a, b) => a[1].localeCompare(b[1]));
      select.replaceChildren();
      option(select, "", "All");
      for (const [key, value] of sorted) option(select, key, value);
      if (values.has(selected)) select.value = selected;
      if (field === "category") {
        const suggestions = byId("equipment-categories");
        suggestions.replaceChildren();
        for (const [, value] of sorted) option(suggestions, value, value);
      }
    }
  }

  function equipmentLink(label, route, className) {
    const link = node("a", label, className);
    link.href = routeUrl(route).href;
    link.dataset.equipmentLink = equipmentHash(route.kind, route.id);
    equipmentRoutes.set(link, route);
    link.addEventListener("click", (event) => {
      if (!isPlainNavigationClick(event)) return;
      event.preventDefault();
      void navigate(route, { opener: link.closest("#equipment-grid") ? link : undefined });
    });
    return link;
  }

  function renderCatalog() {
    const query = textKey(byId("equipment-search").value);
    const filters = catalogFilters.map((field) => [field, byId(`equipment-${field}-filter`).value]);
    const filterCount = filters.filter(([, value]) => value).length;
    filterToolbar.update(filterCount + Number(byId("equipment-retired").checked) + Number(byId("equipment-archived").checked));
    const filtering = filterCount > 0;
    const visible = records.filter(unitVisible);
    const matchingRoots = new Set();
    const wholeProducts = new Set();
    const componentCounts = new Map();
    const differingLocations = new Set();
    for (const item of visible) {
      const root = visibleRoot(item);
      const location = equipmentLocation(item);
      if (location.differs) differingLocations.add(root.id);
      if (filters.some(([field, value]) => value && textKey(field === "location" ? location.name : item[field]) !== value)) continue;
      const terms = [item.name, item.product?.name, location.name, item.manufacturer, item.model,
        item.serial, item.category].filter(Boolean).join(" ");
      if (!textKey(terms).includes(query)) continue;
      matchingRoots.add(root.id);
      if (item.id !== root.id) componentCounts.set(root.id, (componentCounts.get(root.id) ?? 0) + 1);
      else if (!filtering && item.product_id) wholeProducts.add(item.product_id);
    }
    const products = new Map();
    const cards = [];
    for (const item of visible) {
      if (visibleRoot(item) !== item) continue;
      if (!matchingRoots.has(item.id) && !wholeProducts.has(item.product_id)) continue;
      const components = componentCounts.get(item.id) ?? 0;
      if (!item.product) {
        cards.push({ item, units: null, components });
        continue;
      }
      if (!products.has(item.product.id)) products.set(item.product.id, { item: item.product, units: [], components: 0 });
      const product = products.get(item.product.id);
      product.units.push(item);
      product.components += components;
    }
    displayedProducts = products;
    cards.push(...products.values());
    // Put pictured equipment in the gallery. Text-only matches stay compact
    // below it; never fill a catalog with identical "No photo" placeholders.
    cards.sort((a, b) => Number(Boolean(b.item.photo_sha256)) - Number(Boolean(a.item.photo_sha256))
      || a.item.name.localeCompare(b.item.name)
      || (a.item.model || "").localeCompare(b.item.model || "") || a.item.id.localeCompare(b.item.id));
    const nextCards = new Map();
    for (const { item, units, components } of cards) {
      const kind = units ? "product" : "unit";
      const key = equipmentHash(kind, item.id);
      const match = components && (query || filtering) ? countLabel(components, "matching component") : null;
      const retiredCount = units?.filter((unit) => !unit.catalog_archived && unit.status === "retired").length;
      const archivedCount = units?.filter((unit) => unit.catalog_archived).length;
      const meta = units
        ? metadata(item.name, productLocations(units), item.manufacturer, item.model, countLabel(units.length, "unit"), match,
          retiredCount ? `${retiredCount} retired` : null, archivedCount ? `${archivedCount} archived` : null)
        : [unitMetadata(item), match].filter(Boolean).join(" · ");
      const service = nextService(units ?? [item]);
      const issue = (units ?? [item]).some((unit) => differingLocations.has(unit.id));
      const previous = renderedCards.get(key);
      const link = previous?.link ?? equipmentLink("", selection(kind, item.id), "equipment-card");
      const name = item.name;
      const sha = item.photo_sha256 ?? null;
      const photo = !sha ? null : previous?.sha === sha ? previous.photo
        : photoFrame(sha, units ? productPath(item.id) : equipmentPath(item.id), gridPhotos, "");
      if (!previous || previous.name !== name || previous.meta !== meta
        || previous.issue !== issue || previous.photo !== photo || previous.service !== service) {
        const copy = node("span", undefined, "equipment-card-copy");
        copy.append(node("span", name, "equipment-card-name"));
        if (meta) copy.append(node("span", meta, "equipment-card-meta"));
        if (service) {
          const date = node("span", service, "service-date");
          date.id = `service-${kind}-${item.id}`;
          copy.append(date);
          link.setAttribute("aria-describedby", date.id);
        } else link.removeAttribute("aria-describedby");
        if (issue) copy.append(locationWarning());
        link.classList.toggle("without-photo", !photo);
        link.replaceChildren(...(photo ? [photo, copy] : [copy]));
      }
      if (service) link.setAttribute("aria-label", [name, meta, issue && "Location differs"].filter(Boolean).join(", "));
      else link.removeAttribute("aria-label");
      nextCards.set(key, { link, photo, sha, name, meta, issue, service });
    }
    for (const [key, { link }] of renderedCards) {
      if (!nextCards.has(key)) link.remove();
    }
    let index = 0;
    for (const { link } of nextCards.values()) {
      if (grid.children[index] !== link) grid.insertBefore(link, grid.children[index] ?? null);
      index++;
    }
    renderedCards = nextCards;
    const units = cards.reduce((total, card) => total + (card.units?.length ?? 1), 0);
    const components = cards.reduce((total, card) => total + card.components, 0);
    const counts = [countLabel(cards.length, "item")];
    if (components || products.size) counts.push(countLabel(units, "unit"));
    if (components) counts.push(countLabel(components, "component"));
    byId("equipment-status").textContent = cards.length ? counts.join(" · ") : "";
    const empty = byId("equipment-empty");
    const filtered = Boolean(query) || filtering || byId("equipment-retired").checked || byId("equipment-archived").checked;
    catalogSearch?.setActive(filtered);
    byId("clear-catalog").hidden = !catalogSearch || !filtered || !cards.length;
    empty.hidden = cards.length > 0;
    if (!empty.hidden) {
      byId("equipment-empty-heading").textContent = !records.length ? "No equipment added yet"
        : filtered ? "No equipment matches these filters." : "No current equipment";
      const help = byId("equipment-empty-help");
      help.hidden = !records.length || filtered;
      help.textContent = help.hidden ? "" : "Show retired or archived equipment to browse earlier records.";
      byId("clear-equipment-filters").hidden = !records.length || !filtered;
    }
  }

  function unitVisible(item) {
    if (item.catalog_archived) return byId("equipment-archived").checked;
    return item.status !== "retired" || byId("equipment-retired").checked;
  }

  function visibleRoot(item) {
    const parent = unitsById.items.get(item.part_of);
    return parent && unitVisible(parent) ? parent : item;
  }

  async function showDetail(id, opener, routeCurrent) {
    const current = ++detailGeneration;
    const [data, related, registry] = await Promise.all([
      api(`${equipmentPath(id)}?include_product=true`),
      api(`${equipmentPath(id)}/tasks`),
      loadRegistry(),
    ]);
    if (current !== detailGeneration || !routeCurrent()) return;
    if (updateRegistryLocations(registry)) {
      populateFilters();
      renderCatalog();
    }
    record = data;
    detailOpener = opener;
    byId("equipment-detail-error").textContent = "";
    showEquipment(data, related.items);
    openDetail();
  }

  function openDetail() {
    const title = byId("equipment-detail-title");
    if (!detail.open) detail.showModal();
    byId("equipment-detail-body").scrollTop = 0;
    title.focus();
  }

  function detailOverview(item, path) {
    const content = byId("equipment-detail-content");
    detailPhotos.reset();
    const overview = node("div", undefined, "equipment-overview");
    const facts = node("div", undefined, "equipment-facts");
    if (item.photo_sha256) {
      overview.classList.add("with-photo");
      overview.append(photoFrame(item.photo_sha256, path, detailPhotos, `Photo of ${item.name}`, true));
    }
    overview.append(facts);
    content.replaceChildren(overview);
    return { content, facts };
  }

  function showProduct(id, opener, selectedUnits = null) {
    const all = records.filter((item) => item.product_id === id);
    const product = all[0]?.product;
    if (!product) return false;
    const visible = selectedUnits ?? all.filter(unitVisible);
    const units = visible.length ? visible : all;
    ++detailGeneration;
    record = null;
    detailOpener = opener;
    byId("equipment-detail-error").textContent = "";
    byId("equipment-detail-title").textContent = product.name;
    byId("equipment-place").textContent = metadata(product.name, productLocations(units), product.manufacturer, product.model,
      countLabel(units.length, "unit"));
    byId("equipment-place").removeAttribute("title");
    byId("equipment-back").hidden = true;
    byId("equipment-tasks").hidden = true;
    byId("edit-equipment").hidden = true;
    const { facts } = detailOverview(product, productPath(product.id));
    facts.append(relatedEquipment("Units", units, false));
    appendFacts(facts, product);
    openDetail();
    return true;
  }

  function appendFacts(facts, item) {
    const specs = [
      ["Category", item.category], ["Serial number", item.serial],
      ...item.specs.map((spec) => [spec.label, spec.value]),
    ].filter(([, value]) => value);
    const manual = section("Manuals and references");
    const reorder = section("Replacement parts & supplies");
    const manualLinks = node("div", undefined, "resources");
    const reorderLinks = node("div", undefined, "resources equipment-reorders");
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
      const fields = node("dl", undefined, "kit-detail-list");
      for (const [label, value] of specs) {
        const pair = node("div");
        pair.append(node("dt", label), node("dd", value));
        fields.append(pair);
      }
      facts.append(fields);
    }
    const original = item.reorder_url && safeLink(item.reorder_url, "Original product");
    if (original) {
      original.className = "equipment-original-product";
      original.setAttribute("aria-label", "Original product (opens in a new tab)");
      facts.append(original);
    }
  }

  function relatedEquipment(title, units, includeModel = true) {
    const group = section(title);
    const list = node("ul", undefined, "equipment-related-list");
    for (const unit of [...units].sort((a, b) => a.name.localeCompare(b.name)
      || (equipmentLocation(a).name || "").localeCompare(equipmentLocation(b).name || "") || a.id.localeCompare(b.id))) {
      const row = node("li", undefined, "equipment-related-unit");
      const link = equipmentLink(unit.name, selection("unit", unit.id), "equipment-unit-link");
      row.append(link);
      const meta = unitMetadata(unit, includeModel);
      if (meta) link.setAttribute("aria-label", metadata("", unit.name, meta));
      if (meta) row.append(node("small", meta));
      if (equipmentLocation(unit).differs) row.append(locationWarning());
      list.append(row);
    }
    group.append(list);
    return group;
  }

  function showEquipment(item, related) {
    byId("equipment-detail-title").textContent = item.name;
    byId("equipment-place").textContent = unitMetadata(item);
    const { name, source, differs } = equipmentLocation(item);
    if (source) byId("equipment-place").title = source;
    else byId("equipment-place").removeAttribute("title");
    const back = byId("equipment-back");
    back.hidden = !item.product;
    back.textContent = item.product ? `‹ ${item.product.name}` : "";
    const { content, facts } = detailOverview(item, equipmentPath(item.id));
    byId("edit-equipment").hidden = item.catalog_owned;
    byId("equipment-tasks").hidden = false;
    if (differs) {
      facts.append(node("p", `Home Assistant area is ${name}. Catalog location is ${item.location}.`,
        "equipment-location-note"));
    }
    appendFacts(facts, item);
    const parent = unitsById.items.get(item.part_of);
    if (parent) content.append(relatedEquipment("Part of", [parent]));
    const parts = unitsById.components.get(item.id)?.filter(unitVisible);
    if (parts?.length) content.append(relatedEquipment("Components", parts));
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
    const next = task => task.archived || task.status === "completed" ? null : task.occurrence?.due;
    for (const task of [...related].sort((a, b) => (next(a) ?? "9999").localeCompare(next(b) ?? "9999"))) {
      const entry = node("div", undefined, "equipment-linked-task");
      entry.append(taskLink(task.summary, task.id));
      if (next(task))
        entry.append(node("small", `Due ${displayDate.format(new Date(`${task.occurrence.due}T00:00:00`))}`));
      else if (task.last_completion?.completed_at)
        entry.append(node("small", `Last completed ${displayDate.format(new Date(task.last_completion.completed_at))}`));
      if (task.archived) entry.append(node("small", "Archived"));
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
      target.append(relatedEquipment("Equipment", linked));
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
    option(kind, "reorder", "Replacement part or supply");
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
    chosen.replaceChildren(...[...editTaskIds].map((id) => {
      const label = tasks.get(id)?.summary || id;
      return pickRow(label, "Remove", () => {
        editTaskIds.delete(id);
        renderTaskPicker();
      });
    }));
  }

  const taskPicker = createSearchPicker(byId("equipment-task-picker"), {
    label: "Matching maintenance tasks",
    search: query => [...tasks.values()].filter(item => !editTaskIds.has(item.id)
      && textKey([item.summary, item.name, item.location, item.group].filter(Boolean).join(" ")).includes(textKey(query)))
      .slice(0, 20).map(item => ({id: item.id, label: item.summary, description: item.name})),
    onSelect: ({id}) => { editTaskIds.add(id); renderTaskPicker(); },
  });

  function pickRow(label, action, handle) {
    const row = node("div", undefined, "equipment-pick-row");
    const control = button(action, handle, "quiet small");
    control.setAttribute("aria-label", `${action} ${label}`);
    row.append(node("span", label), control);
    return row;
  }

  function renderReferencePicker() {
    const chosen = byId("equipment-ha-chosen");
    chosen.replaceChildren(...[...editReferences].map(([key, reference]) => pickRow(
      homeAssistantName(reference), "Remove", () => {
        editReferences.delete(key);
        renderReferencePicker();
      },
    )));
    const ready = registry?.status === "ready";
    const full = editReferences.size >= 100;
    const status = byId("equipment-ha-unavailable");
    byId("equipment-ha-search").disabled = !ready || full;
    status.hidden = ready && !full;
    status.textContent = ready ? "100 links. Remove one to add another."
      : "The Home Assistant registry is unavailable. Saved links are kept.";
  }

  const registryPicker = createSearchPicker(byId("equipment-ha-picker"), {
    label: "Matching devices and entities",
    search: query => homeAssistantOptions(query, editReferences),
    onSelect: ({id, reference}) => {
      editReferences.set(id, reference);
      renderReferencePicker();
    },
  });

  async function openEditor(item = null) {
    editorRecord = item;
    taskPicker.reset();
    registryPicker.reset();
    editForm.reset();
    photoInput.disabled = false;
    byId("equipment-photo-label").textContent = item?.photo_sha256 ? "Replace photo" : "Photo";
    byId("equipment-photo-remove-option").hidden = !item?.photo_sha256;
    byId("equipment-edit-title").textContent = item ? "Edit equipment" : "Add equipment";
    byId("equipment-edit-error").textContent = "";
    for (const name of ["name", "location", "category", "model", "serial", "reorder_url"])
      editForm.elements.namedItem(name).value = item?.[name] ?? "";
    manufacturerChoices(item?.manufacturer);
    editForm.elements.namedItem("status").value = item?.status === "retired" ? "retired" : "current";
    byId("equipment-spec-rows").replaceChildren();
    for (const spec of item?.specs ?? []) addSpec(spec);
    byId("equipment-resource-rows").replaceChildren();
    for (const resource of item?.resources ?? []) addResource(resource);
    for (const group of editForm.querySelectorAll("details")) group.open = false;
    editTaskIds = new Set(item?.item_ids ?? []);
    editReferences = new Map((item?.home_assistant ?? []).map((reference) => [referenceKey(reference), reference]));
    tasks = new Map();
    byId("equipment-task-search").disabled = true;
    registry = null;
    renderTaskPicker();
    renderReferencePicker();
    editor.showModal();
    const [taskResult, registryResult] = await Promise.allSettled([
      allPages("v1/items"),
      loadRegistry(),
    ]);
    if (!editor.open || editorRecord !== item) return;
    byId("equipment-task-search").disabled = taskResult.status !== "fulfilled";
    if (taskResult.status === "fulfilled") tasks = new Map(taskResult.value.map((task) => [task.id, task]));
    if (registryResult.status === "fulfilled") registry = registryResult.value;
    renderTaskPicker();
    renderReferencePicker();
  }

  async function saveEquipment(event) {
    event.preventDefault();
    if (editorBusy) return;
    const savingRoute = shownRoute;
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
      if (active === "equipment") await (catalogLoad = loadCatalog());
      if (shownRoute === savingRoute) {
        record = null;
        if (original) returnTo(selection("unit", id));
        else await navigate(selection("unit", id), { replace: true, opener: detailOpener });
      }
    } catch (error) {
      byId(editor.open ? "equipment-edit-error" : "equipment-error").textContent = errorMessage(error);
    } finally {
      editorBusy = false;
      byId("save-equipment").disabled = false;
    }
  }

  function closeDetail(restoreFocus = false) {
    ++detailGeneration;
    detailPhotos.reset();
    record = null;
    const wasOpen = detail.open;
    detail.close();
    if (wasOpen && restoreFocus) {
      const link = detailOpener?.dataset.equipmentLink;
      const replacement = link && renderedCards.get(link)?.link;
      const target = detailOpener?.isConnected ? detailOpener : replacement || byId("equipment-title");
      target.focus();
    }
  }

  function closeEditor() { if (!editorBusy) dismissRoute(); }
  for (const id of ["close-equipment-editor", "cancel-equipment-editor"])
    byId(id).addEventListener("click", closeEditor);
  editor.addEventListener("cancel", (event) => { event.preventDefault(); closeEditor(); });
  detail.addEventListener("cancel", (event) => { event.preventDefault(); dismissRoute(); });
  dismissOnBackdrop(detail, dismissRoute);
  dismissOnBackdrop(editor, closeEditor);
  byId("close-equipment-detail").addEventListener("click", dismissRoute);
  byId("equipment-back").addEventListener("click", () => {
    if (record?.product_id) returnTo(selection("product", record.product_id));
  });
  byId("add-equipment").addEventListener("click", () => void navigate(selection(null, null, "new")));
  byId("edit-equipment").addEventListener("click", () => {
    if (record) void navigate(selection("unit", record.id, "edit"));
  });
  for (const id of ["equipment-task-search", "equipment-ha-search"])
    byId(id).addEventListener("keydown", (event) => { if (event.key === "Enter") event.preventDefault(); });
  byId("add-equipment-spec").addEventListener("click", () => addSpec().focus());
  byId("add-equipment-resource").addEventListener("click", () => addResource().focus());
  editForm.addEventListener("submit", saveEquipment);
  removePhoto.addEventListener("change", () => {
    photoInput.disabled = removePhoto.checked;
    if (removePhoto.checked) photoInput.value = "";
  });
  const search = byId("equipment-search");
  search.addEventListener("input", renderCatalog);
  search.addEventListener("keydown", event => {
    if (event.key === "Enter" && !event.isComposing) catalogSearch?.setOpen(false);
  });
  function clearSecondaryFilters() {
    for (const field of catalogFilters) byId(`equipment-${field}-filter`).value = "";
    for (const id of ["equipment-retired", "equipment-archived"]) byId(id).checked = false;
    renderCatalog();
  }
  const filterToolbar = createFilterToolbar(byId("equipment-filters"), {
    clear: byId("reset-equipment-filters"), onClear: clearSecondaryFilters,
  });
  byId("clear-catalog").addEventListener("click", () => {
    search.value = "";
    clearSecondaryFilters();
    catalogSearch.button.focus({preventScroll: true});
  });
  byId("clear-equipment-filters").addEventListener("click", () => {
    search.value = "";
    clearSecondaryFilters();
    if (catalogSearch) catalogSearch.setOpen(true);
    else search.focus();
  });
  for (const field of catalogFilters)
    byId(`equipment-${field}-filter`).addEventListener("change", renderCatalog);
  for (const id of ["equipment-retired", "equipment-archived"])
    byId(id).addEventListener("change", renderCatalog);
  byId("retry-equipment").addEventListener("click", () => {
    catalogLoad = loadCatalog();
    void retryRoute();
  });

  async function showRoute(route, opener, current) {
    const previous = shownRoute;
    shownRoute = route;
    if (route !== previous && editor.open) editor.close();
    await showView(route.view);
    if (!current()) return;
    if (route.view === "tasks" || !route.id) closeDetail(route.view === "equipment");
    if (route.view !== "equipment") return;

    const origin = opener ?? (detail.open ? detailOpener : byId("equipment-title"));
    if (route.kind === "product") {
      const selected = displayedProducts.get(route.id)?.units;
      if (!showProduct(route.id, origin, selected)) {
        closeDetail(true);
        if (catalogReady) return "missing";
      }
    } else if (route.kind === "unit" && (!detail.open || record?.id !== route.id)) {
      await showDetail(route.id, origin, current);
    }
    if (!current() || !route.editor) return;
    if (route.editor === "edit" && record?.catalog_owned) return "catalog-owned";
    await openEditor(route.id ? record : null);
  }

  return {
    connect(admin) {
      canBrowse = admin;
      views.hidden = !admin && !taskSearch;
      views.querySelectorAll("a")[1].hidden = !admin;
    },
    clearTask,
    setManufacturerOptions(values) {
      manufacturerOptions = values ?? [];
      manufacturerChoices(editForm.elements.namedItem("manufacturer").value);
    },
    showRoute,
    taskEquipment,
    updateLinks() {
      const [tasks, equipment] = views.querySelectorAll("a");
      tasks.href = routeUrl({ view: "tasks" }).href;
      equipment.href = routeUrl({ view: "equipment" }).href;
      for (const link of document.querySelectorAll("a[data-equipment-link]")) {
        link.href = routeUrl(equipmentRoutes.get(link)).href;
      }
    },
  };
}
