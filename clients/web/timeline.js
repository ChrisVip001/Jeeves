/* The rail is outside the transcript: folding work and streaming output must not move its hit targets. */
function conversationTimeline(log, beforeJump, loadThrough) {
  const make = (tag, cls, text = "") => {
    const node = document.createElement(tag);
    node.className = cls;
    node.textContent = text;
    return node;
  };
  const rail = make("nav", "timeline");
  rail.setAttribute("aria-label", "Conversation turns");
  const marks = make("div", "timeline-marks");
  rail.append(marks);
  const preview = make("aside", "timeline-preview");
  preview.id = "timeline-preview";
  preview.setAttribute("aria-label", "Conversation preview");
  rail.hidden = preview.hidden = true;
  log.after(rail, preview);
  let firstLoaded = 0, turns = [], active = -1, shape = "", anchor = null, frame = 0, closeTimer = 0, dirty = true;
  // Pixel pitch of a dot and of a bar (kept in step with app.css), and the most height the rail may take: a short
  // column reads as one control, where marks spread over the whole window read as scattered noise.
  const DOT = 10, BAR = 16, REACH = 168;
  const date = (turn, options) => turn.at ? new Date(turn.at).toLocaleString(undefined, options) : "";
  const time = (turn) => date(turn, { hour: "numeric", minute: "2-digit" });
  const engaged = () => rail.matches(":hover") || preview.matches(":hover")
    || rail.contains(document.activeElement) || preview.contains(document.activeElement);

  function hide() {
    clearTimeout(closeTimer);
    if (anchor) anchor.setAttribute("aria-expanded", "false");
    preview.hidden = true;
    anchor = null;
  }
  function leave() {
    clearTimeout(closeTimer);
    closeTimer = setTimeout(() => { if (!engaged()) { hide(); schedule(); } }, 160);
  }
  function placePreview() {
    if (!anchor || preview.hidden) return;
    const bounds = log.getBoundingClientRect(), mark = anchor.getBoundingClientRect();
    preview.style.maxHeight = `${Math.max(0, bounds.height - 16)}px`;
    preview.style.width = `${Math.min(340, Math.max(0, bounds.width - 48))}px`;
    preview.style.left = `${bounds.left + 36}px`;
    const height = preview.getBoundingClientRect().height;
    preview.style.top = `${Math.max(bounds.top + 8, Math.min(mark.top - height / 2,
      bounds.bottom - height - 8))}px`;
  }
  async function jump(index) {
    const turn = turns[index];
    if (!turn) return;
    hide();
    if (!turn.node && !await loadThrough(index)) return;
    const node = turn.node || log.querySelector(`.you[data-n="${index}"]`);
    if (!node) return;
    beforeJump();
    node.tabIndex = -1;
    node.focus({ preventScroll: true });
    log.scrollTo({ top: log.scrollTop + node.getBoundingClientRect().top
      - log.getBoundingClientRect().top - 16,
      behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "instant" : "smooth" });
  }
  function show(button, start, end) {
    clearTimeout(closeTimer);
    hide();
    anchor = button;
    button.setAttribute("aria-expanded", "true");
    const first = turns[start], last = turns[end];
    preview.replaceChildren(make("div", "timeline-title", first.text));
    const meta = make("div", "timeline-meta");
    if (start === end) {
      meta.append(make("span", "", `${start + 1} of ${turns.length}`), make("span", "", date(first)));
    } else {
      const day = date(first, { month: "short", day: "numeric" });
      const lastDay = date(last, { month: "short", day: "numeric" });
      const range = first.at && last.at ? `${day}, ${time(first)} – `
        + `${day === lastDay ? "" : lastDay + ", "}${time(last)} · ` : "";
      meta.textContent = `${range}${end - start + 1} turns · ${start + 1}–${end + 1} of ${turns.length}`;
    }
    preview.append(meta);
    if (start !== end) {
      const list = make("div", "timeline-list");
      for (let i = start; i <= end; i++) {
        const row = make("button", "timeline-row");
        row.type = "button";
        row.append(make("span", "timeline-time", time(turns[i]) || `${i + 1}`),
          make("span", "timeline-excerpt", turns[i].text));
        row.setAttribute("aria-label", `Turn ${i + 1}: ${turns[i].text}`);
        row.addEventListener("click", () => jump(i));
        list.append(row);
      }
      preview.append(list);
    }
    preview.hidden = false;
    placePreview();
  }
  function marker(start, end) {
    const button = make("button", "timeline-mark" + (start !== end ? " group" : ""));
    button.type = "button";
    button.dataset.start = start;
    button.dataset.end = end;
    button.setAttribute("aria-label", start === end ? `Turn ${start + 1}: ${turns[start].text}`
      : `Turns ${start + 1}–${end + 1}: ${turns[start].text}`);
    button.setAttribute("aria-controls", preview.id);
    button.setAttribute("aria-expanded", "false");
    button.addEventListener("mouseenter", () => show(button, start, end));
    button.addEventListener("focus", () => show(button, start, end));
    button.addEventListener("click", () => jump(start));
    return button;
  }
  // When every turn cannot have a dot, the earliest fold into bars of equal size, counted from the first turn so
  // that a new turn rarely moves them. The latest turns keep their own dots: they are where a reader goes most.
  function layout(count, room) {
    if (count * DOT <= room) return { size: 1, bars: 0 };
    for (let size = 2; size < count; size++) {
      for (let bars = 1; bars * size <= count - 2; bars++) {
        if ((count - bars * size) * DOT + bars * BAR <= room) return { size, bars };
      }
    }
    return { size: 1, bars: 0 };
  }
  function draw(plan) {
    hide();
    marks.replaceChildren();
    // There are no model-generated topics in Jeeves. Consecutive runs of turns keep long chats navigable instead.
    for (let b = 0; b < plan.bars; b++) marks.append(marker(b * plan.size, (b + 1) * plan.size - 1));
    for (let i = plan.bars * plan.size; i < turns.length; i++) marks.append(marker(i, i));
  }
  function update() {
    frame = 0;
    let changed = false;
    if (dirty) {
      dirty = false;
      const nodes = [...log.querySelectorAll(":scope > .you:not(.queued)")];
      const earlier = log.querySelector(".earlier")?.previews || [];
      firstLoaded = earlier.length;
      changed = earlier.length + nodes.length !== turns.length
        || nodes.some((node, i) => node !== turns[i + earlier.length]?.node);
      if (changed) {
        turns = earlier.map((t) => ({ text: t.text || "Attached image", at: t.at * 1000 }));
        turns.push(...nodes.map((node) => ({ node,
          text: node.querySelector(".text")?.textContent.trim().replace(/\s+/g, " ").slice(0, 240) || "Attached image",
          at: Number(node.dataset.at) || 0 })));
      }
    }
    // One turn is all in sight already: a lone mark beside it would be a stray dot, not navigation.
    rail.hidden = turns.length < 2;
    if (turns.length < 2) { active = -1; shape = ""; marks.replaceChildren(); hide(); return; }
    const bounds = log.getBoundingClientRect();
    rail.style.top = `${log.offsetTop + 8}px`;
    rail.style.height = `${Math.max(0, bounds.height - 16)}px`;
    // Binary search avoids measuring every message on each scroll or streamed chunk.
    let low = firstLoaded, high = turns.length;
    while (low < high) {
      const mid = (low + high) >>> 1;
      if (turns[mid].node.getBoundingClientRect().top <= bounds.top + 64) low = mid + 1;
      else high = mid;
    }
    active = log.scrollHeight - log.clientHeight - log.scrollTop < 2
      ? turns.length - 1 : Math.max(firstLoaded, low - 1);
    const plan = layout(turns.length, Math.min(REACH, bounds.height - 24));
    const nextShape = `${turns.length}:${plan.size}:${plan.bars}`;
    // A resize may refold the marks, but not under a pointer or focus that is using them.
    if (changed || (nextShape !== shape && !engaged())) {
      shape = nextShape;
      draw(plan);
    }
    for (const button of marks.children) {
      const current = active >= Number(button.dataset.start) && active <= Number(button.dataset.end);
      if (current) button.setAttribute("aria-current", "step"); else button.removeAttribute("aria-current");
      button.tabIndex = current ? 0 : -1;
      if (current && !engaged()) {
        const top = button.offsetTop;
        if (top < marks.scrollTop || top + button.offsetHeight > marks.scrollTop + marks.clientHeight) {
          marks.scrollTop = top - marks.clientHeight / 2;
        }
      }
    }
    placePreview();
  }
  function schedule() { if (!frame) frame = requestAnimationFrame(update); }
  rail.addEventListener("keydown", (event) => {
    const buttons = [...marks.children], index = buttons.indexOf(document.activeElement);
    let next;
    if (event.key === "ArrowDown") next = Math.min(buttons.length - 1, index + 1);
    if (event.key === "ArrowUp") next = Math.max(0, index - 1);
    if (event.key === "Home") next = 0;
    if (event.key === "End") next = buttons.length - 1;
    if (next !== undefined) { event.preventDefault(); event.stopPropagation(); buttons[next]?.focus(); }
    if (event.key === "ArrowRight" && !preview.hidden) {
      event.preventDefault(); preview.querySelector("button")?.focus();
    }
  });
  for (const node of [rail, preview]) {
    node.addEventListener("mouseenter", () => clearTimeout(closeTimer));
    node.addEventListener("mouseleave", leave);
    node.addEventListener("focusout", leave);
  }
  // Escape dismisses a preview rather than reaching the application's stop-working shortcut.
  document.addEventListener("keydown", (event) => {
    if (event.key !== "Escape" || event.isComposing || event.keyCode === 229 || preview.hidden) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    if (preview.contains(document.activeElement)) anchor?.focus({ preventScroll: true });
    hide();
  }, true);
  document.addEventListener("pointerdown", (event) => {
    if (!rail.contains(event.target) && !preview.contains(event.target)) hide();
  });
  marks.addEventListener("scroll", placePreview, { passive: true });
  log.addEventListener("scroll", schedule, { passive: true });
  window.addEventListener("resize", schedule);
  new ResizeObserver(schedule).observe(log);
  new MutationObserver((changes) => {
    if (changes.some((change) => change.target === log)) dirty = true;
    schedule();
  }).observe(log, { childList: true, subtree: true, characterData: true });
  log.addEventListener("load", schedule, true);
  log.addEventListener("toggle", schedule, true);
  schedule();
}

// Navigation and editing of a conversation at a specific turn.
function timelineActions() {
  "use strict";
  async function rewindPreview(id, n) {
    const data = await api('/api/sessions/' + id + '/rewind-preview?n=' + n);
    if (!Array.isArray(data.details) ||
        data.details.some(file => typeof file?.path !== "string") ||
        (!data.off && (typeof data.plan !== "string" || !data.plan))) {
      throw new Error("Review unavailable. Check the service version.");
    }
    return { ...data, files: data.details };
  }

  function confirmRewind(id, n) {
    return openDialog((box, done) => {
      let plan = null;
      const form = el("form"), header = el("div", "rewind-header");
      const title = el("h2", "", "Confirm Undo");
      title.id = "rewind-title";
      box.setAttribute("aria-labelledby", title.id);
      const close = el("button", "icon rewind-close");
      close.type = "button";
      close.setAttribute("aria-label", "Close");
      close.append(icon("close"));
      close.addEventListener("click", () => done(null));
      header.append(title, close);
      const about = el("p", "", "The conversation will go back to before this message.");
      const label = el("label", "rewind-option"), files = el("input");
      files.type = "checkbox";
      files.name = "revert-files";
      files.checked = true;
      let desiredFiles = true, loading = true, conflicts = 0;
      label.append(files, el("span", "", "Revert file changes"));
      const listing = el("div", "rewind-files");
      const status = el("p", "rewind-status", "Loading changes…");
      status.setAttribute("role", "status");
      const actions = el("div", "row"), cancel = el("button", "btn", "Cancel");
      cancel.type = "button";
      cancel.addEventListener("click", () => done(null));
      const confirm = el("button", "btn rewind-confirm", "Confirm");
      confirm.type = "submit";
      confirm.disabled = true;
      const enter = el("kbd", "", "↵");
      enter.setAttribute("aria-hidden", "true");
      confirm.append(enter);
      actions.append(cancel, confirm);
      form.append(header, about, label, listing, status, actions);
      box.append(form);
      const active = () => box.open && form.isConnected && view.session === id;
      form.addEventListener("submit", (event) => {
        event.preventDefault();
        const revert = files.checked && !files.disabled;
        if (confirm.disabled || !active()) return;
        done({ what: revert ? "both" : "conversation", force: revert && conflicts > 0, plan: revert ? plan : null });
      });
      box.onkeydown = (event) => {
        if (event.key === "Enter" && event.target === box && !composing(event)) {
          event.preventDefault();
          if (!confirm.disabled) form.requestSubmit();
        }
      };
      // Overwriting someone else's change to the same lines is a separate, named choice.
      const relabel = () => {
        confirm.firstChild.textContent = conflicts && files.checked && !files.disabled ? "Revert anyway" : "Confirm";
        confirm.classList.toggle("danger", Boolean(conflicts && files.checked && !files.disabled));
      };
      relabel();
      files.addEventListener("change", () => {
        desiredFiles = files.checked;
        listing.classList.toggle("not-restoring", !files.checked);
        confirm.disabled = loading && desiredFiles;
        relabel();
      });
      const load = async () => {
        status.textContent = "Loading changes…";
        status.hidden = false;
        loading = true;
        confirm.disabled = desiredFiles;
        try {
          const data = await rewindPreview(id, n);
          plan = data.plan || null;
          if (!active()) return;
          listing.replaceChildren();
          for (const file of data.files) {
            const row = el("div", "rewind-file");
            const mark = el("span", "rewind-file-icon");
            mark.innerHTML = fileIcon(file.path);
            mark.setAttribute("aria-hidden", "true");
            const name = el("span", "file-name", file.path);
            name.title = file.path;
            row.append(mark, name);
            if (file.conflict) row.append(el("span", "rewind-conflict", "Overwrites your changes"));
            else if (file.kept) row.append(el("span", "rewind-kept", "Keeps your changes"));
            if (file.status === "A") row.append(el("span", "removed", "Delete"));
            else if (file.status === "D") row.append(el("span", "added", "Restore"));
            else if (file.binary) row.append(el("span", "", "Restore"));
            else row.append(el("span", "added", `+${file.added}`), el("span", "removed", `−${file.deleted}`));
            listing.append(row);
          }
          files.disabled = Boolean(data.off) || !data.files.length;
          files.checked = desiredFiles && !files.disabled;
          listing.classList.toggle("not-restoring", !files.checked);
          conflicts = data.files.filter((file) => file.conflict).length;
          relabel();
          status.textContent = data.off || (conflicts
            ? `${plural(conflicts, "file")} also changed after the agent edited ${conflicts > 1 ? "them" : "it"}, in the `
              + "same places. Reverting replaces those changes; you can put them back afterwards."
            : data.files.length ? ""
              : "No file changes to revert.");
          status.hidden = !status.textContent;
        } catch (error) {
          if (!active()) return;
          plan = null;
          files.disabled = true;
          files.checked = false;
          recordDiag("rewind-preview", error.message);
          status.replaceChildren(el("span", "", "File preview unavailable. Only the conversation can be rewound."),
            el("span", "rewind-error-detail", error.message));
          const retry = el("button", "btn", "Try again");
          retry.type = "button";
          retry.addEventListener("click", load);
          status.append(retry);
          if (error.httpStatus === 404 && window.jeevesWorkbench) {
            const health = el("button", "btn", "Service health");
            health.type = "button";
            health.addEventListener("click", () => { done(null); window.jeevesWorkbench.open("health"); });
            status.append(health);
          }
        }
        loading = false;
        if (active()) confirm.disabled = false;
      };
      void load();
    }, "rewind-dialog");
  }

  function restoreUserMessage(text) {
    const message = splitMessageFiles(text);
    if (message.text) putInInput(message.text);
    for (const file of message.files) {
      if (!view.files.some((f) => f.path === file.path)) view.files.push(file);
    }
    drawThumbs();
  }

  const rewind = guard(async (n, text) => {
    if (!view.state) return;
    const id = view.session, load = sessionLoad;
    const current = () => load === sessionLoad && view.session === id;
    // The event stream can lag behind Stop (or a turn started in another window).
    const latest = await api(`/api/sessions/${id}`);
    if (!current()) return;
    setState(latest.state);
    if (atWork(latest.state)) {
      toast(latest.state.stopping ? "still stopping — try again in a moment" : "this waits until the model is done");
      return;
    }
    notice("");
    const choice = await confirmRewind(id, n);
    if (!choice || !current()) return;
    const done = await api(`/api/sessions/${id}/rewind`, { n, what: choice.what, force: choice.force, plan: choice.plan });
    if (!current()) return;
    if (done.conversation) drawHistory(done.history);
    setState(done.state);
    if (done.text) restoreUserMessage(done.text);
    if (done.pictures && done.pictures.length) await attachStored(done.pictures);   // its images, back with it
    if (!current()) return;
    keepDraft();
    const overwritten = done.overwritten || [];
    toast(overwritten.length ? `rewound; your changes to ${plural(overwritten.length, "file")} were replaced`
      : done.conversation ? "rewound" : `${plural(done.files.length, "file")} restored`,
    overwritten.length ? ["Put them back", putBack(id)] : null);
    refreshChanged();
    loadOverview().catch(() => {});
  }, true);

  // What a forced rewind replaced, back as the person had it.
  function putBack(id) {
    return async () => {
      try {
        const done = await api(`/api/sessions/${id}/put-back`, {});
        if (view.session === id) setState(done.state);
        toast(`${plural(done.files.length, "file")} put back`);
        refreshChanged();
      } catch (error) { toast(error.message); }
    };
  }

  // A conversation rewind never rolls back a shell action. For a command
  // interruption, put the request back in the editor unless resend is explicit.
  function turnReceipt(ev, text) {
    const receipt = add(withLinks(el("div", "receipt " + (ev.status === "interrupted" ? "" : "err")), text));
    const asked = view.asked;
    if (ev.not_started || !asked || !Number.isSafeInteger(asked.n)) return;
    const { ran, images } = asked;
    const actions = el("div", "again");
    const button = (label, run) => {
      const b = el("button", "btn", label);
      b.type = "button";
      b.addEventListener("click", run);
      actions.append(b);
    };
    if (ran) {
      button("Review commands", () => {
        for (let node = receipt.previousElementSibling; node && !node.matches(".you:not(.queued)");
             node = node.previousElementSibling) {
          if (node.matches(".turn")) {
            node.open = true;
            node.querySelector("summary").focus();
          }
        }
      });
      button("Review changes", () => showChanges());
    }
    if (ev.status === "error" || ev.status === "interrupted") {
      button("Edit and continue", () => recover(asked, false));
      // Replayed history stores text, but it cannot prove all original images are present.
      if (!images && !asked.replayed) button("Resend original", () => recover(asked, true));
    }
    if (actions.childElementCount) receipt.append(actions);
  }

  const recover = guard(async (asked, resend) => {
    if (!view.state || atWork(view.state)) { toast("this waits until the model is done"); return; }
    const { n, text } = asked;
    const id = view.session, load = sessionLoad;
    const current = () => view.session === id && sessionLoad === load;
    const ok = await confirmDialog(resend ? "Send the original request again?" : "Return the request to your draft?",
      resend ? "This rewinds the conversation only. Files and external actions remain. Commands may run again."
        : "This rewinds only the conversation. Files and external actions remain. Review the draft before sending.",
      resend ? "Resend original" : "Return to draft", { danger: resend, extra: el("p", "raw", clipTitle(text, 240)) });
    if (!ok || !current() || view.asked !== asked || atWork(view.state)) return;
    const done = await api(at("rewind"), { n, what: "conversation" });
    if (!current()) return;
    drawHistory(done.history);
    setState(done.state);
    refreshChanged();
    if (!resend) {
      restoreUserMessage(text);
      if (asked.images) notice("Reattach the original images before sending.");
      else if (asked.replayed) notice("Check the restored text and reattach any images before sending.");
      keepDraft();
      input.focus();
      return;
    }
    const sentState = view.state;
    view.unsent = () => restoreUserMessage(text);
    try {
      await api(at("message"), { text });
    } catch (err) {
      if (!current()) return;
      view.unsent?.();
      view.unsent = null;
      throw err;
    }
    if (!current()) return;
    view.turnStart = Date.now();
    if (view.state === sentState) setState({ ...view.state, busy: true, stopping: false });
    input.focus();
  });

  const branch = guard(async (n) => {
    if (view.state && view.state.busy) { toast("this waits until the model is done"); return; }
    const done = await api(at("branch"), { n });
    await openSession(done.id);
    loadOverview();
    toast("branched into a new chat");
  });

  function pickRewind() {
    const mine = [...log.querySelectorAll(".you .back")];
    if (!mine.length) { toast("nothing to go back to yet"); return; }
    mine[mine.length - 1].click();
  }
  return { rewind, restoreUserMessage, turnReceipt, branch, pickRewind };
}
