/** Floating overlays: model picker and approval requests. */

import type { ModelInfo } from "./api";

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className = "", text = ""): HTMLElementTagNameMap[K] {
  const element = document.createElement(tag);
  if (className) element.className = className;
  if (text) element.textContent = text;
  return element;
}

export interface ModelPickerOptions {
  models: ModelInfo[];
  currentId?: string;
  onPick(id: string, providerID: string): void;
  onClose(): void;
}

export function mountModelPicker(host: HTMLElement, options: ModelPickerOptions): void {
  host.replaceChildren();
  const scrim = el("div", "overlay-scrim");
  const card = el("div", "overlay-card model-picker");
  const head = el("div", "overlay-head");
  head.append(el("strong", "", "Choose a model"));
  const close = el("button", "ui-btn", "✕");
  close.addEventListener("click", () => options.onClose());
  head.append(close);
  const search = el("input", "ui-input");
  search.placeholder = "Search models…";
  const list = el("div", "overlay-list");
  const efforts = el("div", "ui-seg");
  for (const effort of ["Default", "Low", "Medium", "High"]) {
    const button = el("button", "ui-btn", effort);
    if (effort === "Default") button.classList.add("active");
    button.addEventListener("click", () => {
      for (const other of efforts.children) other.classList.toggle("active", other === button);
    });
    efforts.append(button);
  }
  const footer = el("div", "overlay-footer");
  footer.append(efforts);

  function render(): void {
    list.replaceChildren();
    const query = search.value.trim().toLowerCase();
    const models = options.models.filter((model) =>
      `${model.providerID} ${model.name ?? ""} ${model.modelID ?? ""}`.toLowerCase().includes(query),
    );
    for (const model of models) {
      const item = el("button", "overlay-item");
      if (model.id === options.currentId) item.classList.add("selected");
      item.append(el("span", "overlay-item-name", model.name ?? model.modelID ?? model.id));
      item.append(el("span", "overlay-item-meta", model.providerID));
      item.addEventListener("click", () => {
        options.onPick(model.id, model.providerID);
        options.onClose();
      });
      list.append(item);
    }
    if (!models.length) list.append(el("div", "ui-empty", "No matching models"));
  }
  search.addEventListener("input", render);
  render();

  card.append(head, search, list, footer);
  scrim.append(card);
  scrim.addEventListener("click", (event) => {
    if (event.target === scrim) options.onClose();
  });
  host.append(scrim);
}

export interface ApprovalRequest {
  id: string;
  sessionId?: string;
  title: string;
  command?: string;
}

export interface ApprovalOptions {
  requests: ApprovalRequest[];
  onReply(request: ApprovalRequest, decision: "once" | "always" | "reject"): void;
}

export function mountApprovals(host: HTMLElement, options: ApprovalOptions): void {
  host.replaceChildren();
  if (!options.requests.length) {
    host.hidden = true;
    return;
  }
  host.hidden = false;
  for (const request of options.requests) {
    const row = el("div", "approval-row");
    row.append(el("span", "approval-title", request.title));
    if (request.command) row.append(el("code", "ui-code", request.command));
    const deny = el("button", "ui-btn", "Decline");
    deny.addEventListener("click", () => options.onReply(request, "reject"));
    const once = el("button", "ui-btn ui-btn-primary", "Allow");
    once.addEventListener("click", () => options.onReply(request, "once"));
    const always = el("button", "ui-btn", "Always allow");
    always.addEventListener("click", () => options.onReply(request, "always"));
    row.append(deny, always, once);
    host.append(row);
  }
}
