// Rally website — vanilla JS, no build step, no external requests.
// Hero: subtle perspective tilt + per-layer parallax (real screenshot layers).
// Reveal-on-scroll (JS-gated, page is fully visible without JS), copy buttons, mobile nav.
// Stats and terminal text are static in the HTML — no count-up, no typing gimmicks.
// All motion stops for prefers-reduced-motion, offscreen hero, or hidden tab.
(() => {
  "use strict";
  // This script running is what earns the .js gate (reveal hiding, collapsed
  // mobile nav). Cancel the inline fallback that would drop .js if we hadn't.
  document.documentElement.classList.add("js");
  if (window.__rallyJsFallback) {
    clearTimeout(window.__rallyJsFallback);
    delete window.__rallyJsFallback;
  }
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const finePointer = matchMedia("(pointer: fine)");

  /* ---------- mobile nav ---------- */
  const nav = document.getElementById("nav");
  const toggle = document.getElementById("navToggle");
  const navLinks = document.getElementById("navLinks");
  if (nav && toggle) {
    const mobileNav = matchMedia("(max-width: 860px)");
    // Closed mobile panel: inert on top of CSS visibility:hidden, so its
    // links are neither tabbable nor exposed. Desktop links never inert.
    const syncNav = () => {
      const open = nav.classList.contains("open");
      toggle.setAttribute("aria-expanded", String(open));
      if (navLinks) navLinks.inert = mobileNav.matches && !open;
    };
    toggle.addEventListener("click", () => {
      nav.classList.toggle("open");
      syncNav();
    });
    nav.querySelectorAll(".nav-links a").forEach(a =>
      a.addEventListener("click", () => {
        nav.classList.remove("open");
        syncNav();
      }));
    nav.addEventListener("keydown", e => {
      if (e.key === "Escape" && nav.classList.contains("open")) {
        nav.classList.remove("open");
        syncNav();
        toggle.focus();
      }
    });
    if (mobileNav.addEventListener) mobileNav.addEventListener("change", syncNav);
    else if (mobileNav.addListener) mobileNav.addListener(syncNav);
    syncNav();
  }

  /* ---------- copy buttons ---------- */
  document.querySelectorAll("[data-copy]").forEach(btn => {
    btn.addEventListener("click", async () => {
      const text = btn.getAttribute("data-copy");
      try { await navigator.clipboard.writeText(text); }
      catch {
        const ta = document.createElement("textarea");
        ta.value = text; document.body.appendChild(ta);
        ta.select(); document.execCommand("copy"); ta.remove();
      }
      const label = btn.querySelector("span");
      const old = label ? label.textContent : "";
      if (label) label.textContent = "Copied";
      btn.classList.add("done");
      // aria-label overrides the visible label, so announce via live region.
      const status = document.getElementById("copyStatus");
      if (status) status.textContent = "Copied: " + text;
      setTimeout(() => {
        if (label) label.textContent = old;
        btn.classList.remove("done");
        if (status) status.textContent = "";
      }, 1600);
    });
  });

  /* ---------- reveal on scroll ---------- */
  const revealEls = document.querySelectorAll(".reveal:not(.in)");
  if (reduced.matches || !("IntersectionObserver" in window)) {
    revealEls.forEach(el => el.classList.add("in"));
  } else {
    const io = new IntersectionObserver(entries => {
      entries.forEach((e, i) => {
        if (e.isIntersecting) {
          e.target.style.transitionDelay = `${Math.min(i * 70, 210)}ms`;
          e.target.classList.add("in");
          io.unobserve(e.target);
        }
      });
    }, { threshold: 0.12, rootMargin: "0px 0px -6% 0px" });
    revealEls.forEach(el => io.observe(el));
  }

  /* ---------- hero parallax ---------- */
  const stage = document.getElementById("stage");
  const scene = document.getElementById("scene");
  if (!stage || !scene || reduced.matches || !finePointer.matches) return;
  const layers = [...scene.querySelectorAll(".layer")].map(el => ({
    el, depth: parseFloat(el.getAttribute("data-depth") || "8")
  }));
  let tx = 0, ty = 0, cx = 0, cy = 0, raf = 0, visible = true;

  const render = () => {
    cx += (tx - cx) * 0.065;
    cy += (ty - cy) * 0.065;
    scene.style.transform =
      `rotateX(${(-cy * 2.6).toFixed(3)}deg) rotateY(${(cx * 3.4).toFixed(3)}deg)`;
    for (const { el, depth } of layers) {
      el.style.transform =
        `translate3d(${(cx * depth).toFixed(2)}px, ${(cy * depth * 0.62).toFixed(2)}px, ${depth * 2.2}px)`;
    }
    if (visible && !document.hidden &&
        (Math.abs(tx - cx) > 0.0004 || Math.abs(ty - cy) > 0.0004)) {
      raf = requestAnimationFrame(render);
    } else raf = 0;
  };
  const kick = () => { if (!raf && visible && !document.hidden) raf = requestAnimationFrame(render); };

  addEventListener("pointermove", e => {
    if (!visible) return;
    tx = (e.clientX / innerWidth - 0.5) * 2;
    ty = (e.clientY / innerHeight - 0.5) * 2;
    kick();
  }, { passive: true });
  document.addEventListener("mouseleave", () => { tx = 0; ty = 0; kick(); });

  new IntersectionObserver(entries => {
    visible = entries[0].isIntersecting;
    if (visible) kick();
    else if (raf) { cancelAnimationFrame(raf); raf = 0; }
  }, { threshold: 0.02 }).observe(stage);
  document.addEventListener("visibilitychange", () => {
    if (document.hidden && raf) { cancelAnimationFrame(raf); raf = 0; }
    else kick();
  });
})();
