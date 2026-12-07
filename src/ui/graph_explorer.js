/* Trimtab V1.3 — Explorateur Graphe de Code Multi-Dépôts 2D/3D façon Obsidian (100 % hors ligne, zéro CDN) */
(function () {
  "use strict";

  const STORAGE_KEY = "trimtab-graph-settings-v1";

  const DEFAULT_SETTINGS = {
    mode: "2d",
    limitNodes: 800,
    includeOrphans: true,
    colorBy: "repo",
    labelsOnZoom: true,
    showArrows: true,
    nodeScale: 1.0,
    edgeWidth: 1.0,
    centerForce: 0.22,
    repulsion: 1.15,
    linkDistance: 68,
    settingsOpen: true,
  };

  const KIND_COLORS = {
    function: "#38bdf8",
    method: "#60a5fa",
    struct: "#a78bfa",
    class: "#c084fc",
    trait: "#f472b6",
    interface: "#fb7185",
    enum: "#f59e0b",
    const: "#34d399",
    type: "#2dd4bf",
    module: "#94a3b8",
  };

  const LANG_COLORS = {
    rust: "#f97316",
    typescript: "#38bdf8",
    javascript: "#facc15",
    python: "#4ade80",
    go: "#22d3ee",
    c: "#94a3b8",
    cpp: "#818cf8",
    java: "#fb7185",
    c_sharp: "#c084fc",
    markdown: "#a78bfa",
  };

  function hashString(str) {
    let h = 2166136261 >>> 0;
    const s = String(str || "");
    for (let i = 0; i < s.length; i++) {
      h ^= s.charCodeAt(i);
      h = Math.imul(h, 16777619) >>> 0;
    }
    return h >>> 0;
  }

  function deterministicColor(key, isLight) {
    const h = hashString(key);
    const hue = (h * 137.508) % 360;
    const sat = isLight ? 68 : 74;
    const light = isLight ? 42 : 60;
    return `hsl(${hue.toFixed(1)}, ${sat}%, ${light}%)`;
  }

  function isLightTheme() {
    return document.documentElement.dataset.theme === "light";
  }

  function escHtml(s) {
    return String(s ?? "").replace(/[&<>"']/g, (c) => ({
      "&": "&amp;",
      "<": "&lt;",
      ">": "&gt;",
      '"': "&quot;",
      "'": "&#39;",
    }[c]));
  }

  function loadSettings() {
    try {
      const raw = localStorage.getItem(STORAGE_KEY);
      if (!raw) return Object.assign({}, DEFAULT_SETTINGS);
      return Object.assign({}, DEFAULT_SETTINGS, JSON.parse(raw));
    } catch {
      return Object.assign({}, DEFAULT_SETTINGS);
    }
  }

  function saveSettings(s) {
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(s));
    } catch {
      /* stockage indisponible */
    }
  }

  class ObsidianGraphExplorer {
    constructor(deps) {
      this.api = deps.api;
      this.toast = deps.toast;
      this.getProject = deps.getProject;
      this.onReindexed = deps.onReindexed || (() => {});

      this.settings = loadSettings();
      this.projectId = null;
      this.data = null; // raw backend payload
      this.nodes = [];
      this.nodeById = new Map();
      this.edges = [];
      this.adj = new Map(); // id -> Set<id>
      this.repoAnchors = new Map(); // repo_id -> { x, y, z, color, count }

      // Active client-side filter sets (null = all enabled)
      this.enabledRepos = null;
      this.enabledKinds = null;
      this.enabledLangs = null;
      this.liveSearch = "";
      this.semanticHitIds = new Set();
      this.semanticHits = [];

      // Selection & interaction
      this.hoveredId = null;
      this.selectedId = null;
      this.draggingNode = null;
      this.pointerDown = false;
      this.pointerMode = null; // "pan" | "orbit" | "node"
      this.lastPtr = { x: 0, y: 0 };
      this.downPtr = { x: 0, y: 0 };
      this.movedSinceDown = false;

      // 2D camera
      this.cam2d = { x: 0, y: 0, zoom: 1.0, tx: 0, ty: 0, tzoom: 1.0, flying: false };
      // 3D orbital camera
      this.cam3d = {
        yaw: 0.55,
        pitch: 0.32,
        dist: 620,
        cx: 0,
        cy: 0,
        cz: 0,
        tcx: 0,
        tcy: 0,
        tcz: 0,
        tdist: 620,
        flying: false,
      };

      // Physics state
      this.alpha = 1.0;
      this.rafId = null;
      this.running = false;
      this.screenCache = []; // for hit testing [{ node, sx, sy, sr, depth }]
      this.loadSeq = 0;

      this.canvas = document.getElementById("gxCanvas");
      this.ctx = this.canvas ? this.canvas.getContext("2d") : null;
      this.tooltip = document.getElementById("gxTooltip");

      this.bindUi();
      this.syncControlsFromSettings();
    }

    nodeColor(n) {
      const light = isLightTheme();
      if (this.settings.colorBy === "kind") {
        return KIND_COLORS[n.kind] || deterministicColor(`kind:${n.kind}`, light);
      }
      if (this.settings.colorBy === "language") {
        return LANG_COLORS[n.language] || deterministicColor(`lang:${n.language}`, light);
      }
      return deterministicColor(`repo:${n.repo_id}`, light);
    }

    repoColor(repoId) {
      return deterministicColor(`repo:${repoId}`, isLightTheme());
    }

    bindUi() {
      if (!this.canvas) return;

      const byId = (id) => document.getElementById(id);

      // Mode 2D / 3D
      byId("gxBtn2d")?.addEventListener("click", () => this.setMode("2d"));
      byId("gxBtn3d")?.addEventListener("click", () => this.setMode("3d"));

      // Toolbar actions
      byId("gxBtnFit")?.addEventListener("click", () => this.zoomToFit());
      byId("gxBtnExport")?.addEventListener("click", () => this.exportJson());
      byId("gxBtnReload")?.addEventListener("click", () => this.load(true));
      byId("gxBtnSettings")?.addEventListener("click", () => {
        this.settings.settingsOpen = !this.settings.settingsOpen;
        saveSettings(this.settings);
        this.applySettingsDrawerState();
        this.resizeCanvas();
      });
      byId("gxBtnProvToggle")?.addEventListener("click", () => {
        const panel = byId("gxProvenancePanel");
        if (panel) panel.style.display = panel.style.display === "none" ? "block" : "none";
      });
      byId("gxBtnReindexAll")?.addEventListener("click", () => this.reindexAll());
      byId("gxDetailClose")?.addEventListener("click", () => {
        this.selectedId = null;
        this.renderDetailDrawer(null);
      });

      // Settings controls
      byId("gxLimitSelect")?.addEventListener("change", (e) => {
        this.settings.limitNodes = Number(e.target.value) || 800;
        saveSettings(this.settings);
        this.load(true);
      });
      byId("gxIncludeOrphans")?.addEventListener("change", (e) => {
        this.settings.includeOrphans = Boolean(e.target.checked);
        saveSettings(this.settings);
        this.load(true);
      });
      byId("gxColorBy")?.addEventListener("change", (e) => {
        this.settings.colorBy = e.target.value || "repo";
        saveSettings(this.settings);
        this.renderColorLegend();
      });
      byId("gxLabelsOnZoom")?.addEventListener("change", (e) => {
        this.settings.labelsOnZoom = Boolean(e.target.checked);
        saveSettings(this.settings);
      });
      byId("gxShowArrows")?.addEventListener("change", (e) => {
        this.settings.showArrows = Boolean(e.target.checked);
        saveSettings(this.settings);
      });

      const bindSlider = (id, key, valId, reheat = true) => {
        const el = byId(id);
        if (!el) return;
        el.addEventListener("input", () => {
          this.settings[key] = Number(el.value);
          const lbl = byId(valId);
          if (lbl) lbl.textContent = String(el.value);
          saveSettings(this.settings);
          if (reheat) this.alpha = Math.max(this.alpha, 0.45);
        });
      };
      bindSlider("gxSliderNodeSize", "nodeScale", "gxValNodeSize", false);
      bindSlider("gxSliderEdgeWidth", "edgeWidth", "gxValEdgeWidth", false);
      bindSlider("gxSliderCenter", "centerForce", "gxValCenter", true);
      bindSlider("gxSliderRepulsion", "repulsion", "gxValRepulsion", true);
      bindSlider("gxSliderLinkDist", "linkDistance", "gxValLinkDist", true);

      // Live node search
      const liveInp = byId("gxLiveSearch");
      liveInp?.addEventListener("input", () => {
        this.liveSearch = liveInp.value.trim().toLowerCase();
        this.renderLiveMatches();
      });

      // Semantic search integrated into graph
      const runSem = () => this.runSemanticSearch();
      byId("gxBtnSemantic")?.addEventListener("click", runSem);
      byId("gxSemanticInput")?.addEventListener("keydown", (e) => {
        if (e.key === "Enter") runSem();
      });
      byId("gxBtnSemanticClear")?.addEventListener("click", () => {
        const inp = byId("gxSemanticInput");
        if (inp) inp.value = "";
        this.semanticHitIds.clear();
        this.semanticHits = [];
        const box = byId("gxSemanticResults");
        if (box) box.innerHTML = "";
      });

      // Delegated clicks inside Graph Explorer panels
      const root = byId("gxRoot");
      root?.addEventListener("click", (e) => {
        const jumpId = e.target.closest("[data-gx-jump-id]");
        if (jumpId) {
          const nid = Number(jumpId.dataset.gxJumpId);
          this.focusNodeById(nid);
          return;
        }
        const jumpSym = e.target.closest("[data-gx-jump-name]");
        if (jumpSym) {
          this.focusOrInjectSymbol(jumpSym.dataset.gxJumpName, jumpSym.dataset.gxJumpRepo || null);
          return;
        }
        const semIdx = e.target.closest("[data-gx-sem-idx]");
        if (semIdx) {
          const hit = this.semanticHits[Number(semIdx.dataset.gxSemIdx)];
          if (hit && hit.symbol) this.focusOrInjectSymbolObj(hit.symbol);
          return;
        }
        const unpin = e.target.closest("[data-gx-unpin]");
        if (unpin) {
          const n = this.nodeById.get(Number(unpin.dataset.gxUnpin));
          if (n) {
            n.fx = null;
            n.fy = null;
            n.fz = null;
            this.alpha = Math.max(this.alpha, 0.35);
            this.renderDetailDrawer(n);
          }
          return;
        }
        const reindexBtn = e.target.closest("[data-gx-reindex-repo]");
        if (reindexBtn) {
          this.reindexRepo(reindexBtn.dataset.gxReindexRepo, reindexBtn);
          return;
        }
      });

      // Canvas mouse/wheel interactions
      this.canvas.addEventListener("contextmenu", (e) => e.preventDefault());
      this.canvas.addEventListener("mousedown", (e) => this.onMouseDown(e));
      window.addEventListener("mousemove", (e) => this.onMouseMove(e));
      window.addEventListener("mouseup", () => this.onMouseUp());
      this.canvas.addEventListener("dblclick", (e) => this.onDoubleClick(e));
      this.canvas.addEventListener("wheel", (e) => this.onWheel(e), { passive: false });
      window.addEventListener("resize", () => this.resizeCanvas());
    }

    syncControlsFromSettings() {
      const byId = (id) => document.getElementById(id);
      const s = this.settings;
      if (byId("gxLimitSelect")) byId("gxLimitSelect").value = String(s.limitNodes);
      if (byId("gxIncludeOrphans")) byId("gxIncludeOrphans").checked = Boolean(s.includeOrphans);
      if (byId("gxColorBy")) byId("gxColorBy").value = s.colorBy;
      if (byId("gxLabelsOnZoom")) byId("gxLabelsOnZoom").checked = Boolean(s.labelsOnZoom);
      if (byId("gxShowArrows")) byId("gxShowArrows").checked = Boolean(s.showArrows);
      if (byId("gxSliderNodeSize")) byId("gxSliderNodeSize").value = String(s.nodeScale);
      if (byId("gxValNodeSize")) byId("gxValNodeSize").textContent = String(s.nodeScale);
      if (byId("gxSliderEdgeWidth")) byId("gxSliderEdgeWidth").value = String(s.edgeWidth);
      if (byId("gxValEdgeWidth")) byId("gxValEdgeWidth").textContent = String(s.edgeWidth);
      if (byId("gxSliderCenter")) byId("gxSliderCenter").value = String(s.centerForce);
      if (byId("gxValCenter")) byId("gxValCenter").textContent = String(s.centerForce);
      if (byId("gxSliderRepulsion")) byId("gxSliderRepulsion").value = String(s.repulsion);
      if (byId("gxValRepulsion")) byId("gxValRepulsion").textContent = String(s.repulsion);
      if (byId("gxSliderLinkDist")) byId("gxSliderLinkDist").value = String(s.linkDistance);
      if (byId("gxValLinkDist")) byId("gxValLinkDist").textContent = String(s.linkDistance);
      this.updateModeButtons();
      this.applySettingsDrawerState();
    }

    applySettingsDrawerState() {
      const drawer = document.getElementById("gxSettingsDrawer");
      const btn = document.getElementById("gxBtnSettings");
      if (drawer) drawer.style.display = this.settings.settingsOpen ? "flex" : "none";
      if (btn) btn.classList.toggle("primary", this.settings.settingsOpen);
    }

    updateModeButtons() {
      const b2 = document.getElementById("gxBtn2d");
      const b3 = document.getElementById("gxBtn3d");
      if (b2) b2.classList.toggle("primary", this.settings.mode === "2d");
      if (b3) b3.classList.toggle("primary", this.settings.mode === "3d");
      const hint = document.getElementById("gxModeHint");
      if (hint) {
        hint.textContent = this.settings.mode === "3d"
          ? "3D Orbital : glisser = orbite • Maj+glisser / clic droit = pan • molette = zoom • glisser un nœud = fixer"
          : "2D : glisser fond = pan • molette = zoom • glisser un nœud = fixer • double-clic = libérer";
      }
    }

    setMode(mode) {
      if (mode !== "2d" && mode !== "3d") return;
      this.settings.mode = mode;
      saveSettings(this.settings);
      this.updateModeButtons();
      if (mode === "3d") {
        // Donne une profondeur Z organique si tous les nœuds étaient plats
        for (const n of this.nodes) {
          if (Math.abs(n.z) < 0.01) {
            const anchor = this.repoAnchors.get(n.repo_id);
            const h = hashString(`${n.id}:z`);
            n.z = (anchor ? anchor.z : 0) + (((h % 1000) / 1000) - 0.5) * 140;
          }
        }
      }
      this.alpha = Math.max(this.alpha, 0.55);
      this.zoomToFit();
    }

    startLoop() {
      if (this.running) return;
      this.running = true;
      this.resizeCanvas();
      const tick = () => {
        if (!this.running) return;
        this.stepPhysics();
        this.stepCamera();
        this.draw();
        this.rafId = requestAnimationFrame(tick);
      };
      this.rafId = requestAnimationFrame(tick);
    }

    stopLoop() {
      this.running = false;
      if (this.rafId != null) {
        cancelAnimationFrame(this.rafId);
        this.rafId = null;
      }
    }

    resizeCanvas() {
      if (!this.canvas || !this.canvas.parentElement) return;
      const rect = this.canvas.parentElement.getBoundingClientRect();
      if (rect.width < 10 || rect.height < 10) return;
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const w = Math.floor(rect.width);
      const h = Math.floor(rect.height);
      if (this.canvas.width !== Math.floor(w * dpr) || this.canvas.height !== Math.floor(h * dpr)) {
        this.canvas.width = Math.floor(w * dpr);
        this.canvas.height = Math.floor(h * dpr);
        this.canvas.style.width = `${w}px`;
        this.canvas.style.height = `${h}px`;
      }
      this.width = w;
      this.height = h;
      this.dpr = dpr;
    }

    async load(force = false) {
      const project = this.getProject();
      if (!project) return;
      if (!force && this.projectId === project && this.data) {
        this.startLoop();
        this.resizeCanvas();
        return;
      }
      if (this.projectId !== project) {
        this.projectId = project;
        this.enabledRepos = null;
        this.enabledKinds = null;
        this.enabledLangs = null;
        this.selectedId = null;
        this.semanticHitIds.clear();
        this.semanticHits = [];
      }

      const seq = ++this.loadSeq;
      const statusEl = document.getElementById("gxStatusBadge");
      if (statusEl) statusEl.textContent = "Chargement du graphe…";

      try {
        const params = new URLSearchParams({
          limit_nodes: String(this.settings.limitNodes || 800),
          include_orphans: this.settings.includeOrphans ? "true" : "false",
        });
        if (this.enabledRepos && this.enabledRepos.size > 0 && this.data && this.enabledRepos.size < (this.data.repos || []).length) {
          params.set("repo_id", Array.from(this.enabledRepos).join(","));
        }
        const payload = await this.api(`/v1/projects/${encodeURIComponent(project)}/graph/network?${params.toString()}`);
        if (seq !== this.loadSeq) return;
        this.ingestData(payload);
        this.startLoop();
        this.resizeCanvas();
        this.zoomToFit();
      } catch (err) {
        if (statusEl) statusEl.textContent = "Erreur chargement";
        this.toast(`Graphe : ${err.message}`, "err");
      }
    }

    ingestData(payload) {
      this.data = payload;
      const repos = payload.repos || [];
      const allRepoIds = repos.map((r) => r.id);

      // Anchors déterministes par dépôt (anneau 2D + sphère Fibonacci 3D)
      this.repoAnchors.clear();
      const m = Math.max(1, allRepoIds.length);
      const r2d = m === 1 ? 0 : Math.max(185, 118 * Math.sqrt(m));
      const r3d = m === 1 ? 0 : Math.max(210, 128 * Math.sqrt(m));
      const goldenAngle = Math.PI * (3 - Math.sqrt(5));
      allRepoIds.forEach((rid, i) => {
        const ang = (2 * Math.PI * i) / m - Math.PI / 2;
        const y3 = m === 1 ? 0 : 1 - (i / Math.max(1, m - 1)) * 2;
        const rad = Math.sqrt(Math.max(0, 1 - y3 * y3));
        const theta = goldenAngle * i;
        this.repoAnchors.set(rid, {
          x: Math.cos(ang) * r2d,
          y: Math.sin(ang) * r2d,
          z: Math.sin(theta) * rad * r3d,
          x3: Math.cos(theta) * rad * r3d,
          y3: y3 * r3d,
          z3: Math.sin(theta) * rad * r3d,
          color: this.repoColor(rid),
          count: repos[i]?.nodes_count ?? 0,
        });
      });

      // Conserve les positions des nœuds déjà présents lors d'un rechargement
      const prevMap = this.nodeById;
      this.nodes = [];
      this.nodeById = new Map();

      for (const raw of payload.nodes || []) {
        const prev = prevMap.get(raw.id);
        const anchor = this.repoAnchors.get(raw.repo_id) || { x: 0, y: 0, z: 0 };
        const h1 = hashString(`${raw.id}:x`);
        const h2 = hashString(`${raw.id}:y`);
        const h3 = hashString(`${raw.id}:z`);
        const spread = 120;
        const node = {
          id: raw.id,
          repo_id: raw.repo_id,
          name: raw.name,
          qualified_name: raw.qualified_name,
          kind: raw.kind,
          language: raw.language,
          file_path: raw.file_path,
          start_line: raw.start_line,
          end_line: raw.end_line,
          signature: raw.signature || "",
          degree: raw.degree || 0,
          x: prev ? prev.x : anchor.x + (((h1 % 1000) / 1000) - 0.5) * spread,
          y: prev ? prev.y : anchor.y + (((h2 % 1000) / 1000) - 0.5) * spread,
          z: prev ? prev.z : anchor.z + (((h3 % 1000) / 1000) - 0.5) * spread,
          vx: 0,
          vy: 0,
          vz: 0,
          fx: prev ? prev.fx : null,
          fy: prev ? prev.fy : null,
          fz: prev ? prev.fz : null,
        };
        this.nodes.push(node);
        this.nodeById.set(node.id, node);
      }

      this.edges = [];
      this.adj = new Map();
      for (const e of payload.edges || []) {
        if (!this.nodeById.has(e.source) || !this.nodeById.has(e.target)) continue;
        this.edges.push({ source: e.source, target: e.target, kind: e.kind });
        if (!this.adj.has(e.source)) this.adj.set(e.source, new Set());
        if (!this.adj.has(e.target)) this.adj.set(e.target, new Set());
        this.adj.get(e.source).add(e.target);
        this.adj.get(e.target).add(e.source);
      }

      this.alpha = 1.0;
      this.renderFilterCheckboxes();
      this.renderProvenance();
      this.renderColorLegend();
      this.updateStatusBadge();
      if (this.selectedId && this.nodeById.has(this.selectedId)) {
        this.renderDetailDrawer(this.nodeById.get(this.selectedId));
      } else {
        this.renderDetailDrawer(null);
      }
    }

    isNodeVisible(n) {
      if (this.enabledRepos && !this.enabledRepos.has(n.repo_id)) return false;
      if (this.enabledKinds && !this.enabledKinds.has(n.kind)) return false;
      if (this.enabledLangs && !this.enabledLangs.has(n.language)) return false;
      return true;
    }

    isNodeSearchMatch(n) {
      if (!this.liveSearch) return true;
      const q = this.liveSearch;
      return (
        n.name.toLowerCase().includes(q) ||
        n.qualified_name.toLowerCase().includes(q) ||
        n.file_path.toLowerCase().includes(q) ||
        n.repo_id.toLowerCase().includes(q)
      );
    }

    updateStatusBadge() {
      const badge = document.getElementById("gxStatusBadge");
      if (!badge || !this.data) return;
      const visCount = this.nodes.filter((n) => this.isNodeVisible(n)).length;
      const prov = this.data.provenance || {};
      const trunc = this.data.truncated ? " • échantillon priorisé par degré" : "";
      badge.textContent = `${visCount} / ${prov.total_symbols ?? visCount} nœuds • ${this.edges.length} arêtes${trunc}`;
      badge.className = this.data.truncated ? "badge warn" : "badge accent";
    }

    renderFilterCheckboxes() {
      if (!this.data) return;
      const reposBox = document.getElementById("gxFilterRepos");
      const kindsBox = document.getElementById("gxFilterKinds");
      const langsBox = document.getElementById("gxFilterLangs");

      if (reposBox) {
        const repos = this.data.repos || [];
        reposBox.innerHTML = repos.length
          ? repos
              .map((r) => {
                const checked = !this.enabledRepos || this.enabledRepos.has(r.id);
                const col = this.repoColor(r.id);
                return `<label class="gx-chip"><input type="checkbox" data-gx-repo="${escHtml(r.id)}" ${checked ? "checked" : ""}><span class="gx-swatch" style="background:${col}"></span><span>${escHtml(r.id)}</span><span class="gx-cnt">${r.nodes_count}</span></label>`;
              })
              .join("")
          : '<span class="empty">Aucun dépôt indexé</span>';

        reposBox.querySelectorAll("input[data-gx-repo]").forEach((cb) => {
          cb.addEventListener("change", () => {
            const checked = Array.from(reposBox.querySelectorAll("input[data-gx-repo]:checked")).map(
              (x) => x.dataset.gxRepo
            );
            this.enabledRepos = checked.length === repos.length ? null : new Set(checked);
            this.updateStatusBadge();
            this.alpha = Math.max(this.alpha, 0.25);
          });
        });
      }

      if (kindsBox) {
        const entries = Object.entries(this.data.kinds || {}).sort((a, b) => b[1] - a[1]);
        kindsBox.innerHTML = entries.length
          ? entries
              .map(([k, cnt]) => {
                const checked = !this.enabledKinds || this.enabledKinds.has(k);
                const col = KIND_COLORS[k] || "#94a3b8";
                return `<label class="gx-chip"><input type="checkbox" data-gx-kind="${escHtml(k)}" ${checked ? "checked" : ""}><span class="gx-swatch" style="background:${col}"></span><span>${escHtml(k)}</span><span class="gx-cnt">${cnt}</span></label>`;
              })
              .join("")
          : '<span class="empty">—</span>';

        kindsBox.querySelectorAll("input[data-gx-kind]").forEach((cb) => {
          cb.addEventListener("change", () => {
            const checked = Array.from(kindsBox.querySelectorAll("input[data-gx-kind]:checked")).map(
              (x) => x.dataset.gxKind
            );
            this.enabledKinds = checked.length === entries.length ? null : new Set(checked);
            this.updateStatusBadge();
          });
        });
      }

      if (langsBox) {
        const entries = Object.entries(this.data.languages || {}).sort((a, b) => b[1] - a[1]);
        langsBox.innerHTML = entries.length
          ? entries
              .map(([l, cnt]) => {
                const checked = !this.enabledLangs || this.enabledLangs.has(l);
                const col = LANG_COLORS[l] || deterministicColor(`lang:${l}`, isLightTheme());
                return `<label class="gx-chip"><input type="checkbox" data-gx-lang="${escHtml(l)}" ${checked ? "checked" : ""}><span class="gx-swatch" style="background:${col}"></span><span>${escHtml(l)}</span><span class="gx-cnt">${cnt}</span></label>`;
              })
              .join("")
          : '<span class="empty">—</span>';

        langsBox.querySelectorAll("input[data-gx-lang]").forEach((cb) => {
          cb.addEventListener("change", () => {
            const checked = Array.from(langsBox.querySelectorAll("input[data-gx-lang]:checked")).map(
              (x) => x.dataset.gxLang
            );
            this.enabledLangs = checked.length === entries.length ? null : new Set(checked);
            this.updateStatusBadge();
          });
        });
      }
    }

    renderColorLegend() {
      const box = document.getElementById("gxLegendBar");
      if (!box || !this.data) return;
      const mode = this.settings.colorBy;
      let items = [];
      if (mode === "repo") {
        items = (this.data.repos || []).map((r) => ({
          label: r.id,
          count: r.nodes_count,
          color: this.repoColor(r.id),
        }));
      } else if (mode === "kind") {
        items = Object.entries(this.data.kinds || {})
          .sort((a, b) => b[1] - a[1])
          .map(([k, c]) => ({
            label: k,
            count: c,
            color: KIND_COLORS[k] || deterministicColor(`kind:${k}`, isLightTheme()),
          }));
      } else {
        items = Object.entries(this.data.languages || {})
          .sort((a, b) => b[1] - a[1])
          .map(([l, c]) => ({
            label: l,
            count: c,
            color: LANG_COLORS[l] || deterministicColor(`lang:${l}`, isLightTheme()),
          }));
      }
      box.innerHTML = items
        .slice(0, 14)
        .map(
          (it) =>
            `<span class="gx-leg-item"><span class="gx-swatch" style="background:${it.color}"></span>${escHtml(it.label)} <span class="gx-cnt">${it.count}</span></span>`
        )
        .join("");
    }

    renderProvenance() {
      const metaEl = document.getElementById("gxProvenanceMeta");
      const reposEl = document.getElementById("gxProvenanceRepos");
      if (!this.data) return;
      const p = this.data.provenance || {};
      if (metaEl) {
        metaEl.innerHTML = `
          <span class="badge accent">Modèle : ${escHtml(p.model || "off")}</span>
          <span class="badge">Dims : ${p.dimensions ?? "—"}</span>
          <span class="badge mono">Collection : ${escHtml(p.active_collection || p.collection_alias || "—")}</span>
          <span class="badge">${p.total_files ?? 0} fichiers • ${p.total_symbols ?? 0} symboles • ${p.total_edges ?? 0} arêtes</span>`;
      }
      if (reposEl) {
        const repos = this.data.repos || [];
        reposEl.innerHTML = repos.length
          ? repos
              .map((r) => {
                const col = this.repoColor(r.id);
                const sha = r.last_commit ? r.last_commit.slice(0, 10) : "non indexé";
                return `<div class="gx-repo-card">
                  <div class="row"><span class="gx-swatch" style="background:${col}"></span><strong class="mono">${escHtml(r.id)}</strong></div>
                  <div class="meta"><span>${r.files_count} fichiers</span><span>${r.nodes_count} symboles</span><span class="mono">commit: ${escHtml(sha)}</span></div>
                  <button class="sm" data-gx-reindex-repo="${escHtml(r.id)}">↻ Réindexer ce dépôt</button>
                </div>`;
              })
              .join("")
          : '<div class="empty">Aucun dépôt configuré ou indexé dans ce projet.</div>';
      }
    }

    renderLiveMatches() {
      const box = document.getElementById("gxLiveMatches");
      if (!box) return;
      if (!this.liveSearch) {
        box.innerHTML = "";
        return;
      }
      const matches = this.nodes
        .filter((n) => this.isNodeVisible(n) && this.isNodeSearchMatch(n))
        .slice(0, 12);
      box.innerHTML = matches.length
        ? matches
            .map(
              (n) => `<div class="gx-mini-item" data-gx-jump-id="${n.id}">
                <span class="gx-swatch" style="background:${this.nodeColor(n)}"></span>
                <span class="mono" style="flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${escHtml(n.name)}</span>
                <span class="badge">${escHtml(n.repo_id)}</span>
              </div>`
            )
            .join("")
        : '<div class="meta" style="padding:4px 0">Aucun nœud visible ne correspond.</div>';
    }

    async runSemanticSearch() {
      const inp = document.getElementById("gxSemanticInput");
      const box = document.getElementById("gxSemanticResults");
      const q = inp ? inp.value.trim() : "";
      if (!q) return;
      const project = this.getProject();
      if (!project) return;
      if (box) box.innerHTML = '<div class="meta">Recherche sémantique Qdrant…</div>';
      try {
        const res = await this.api(
          `/v1/projects/${encodeURIComponent(project)}/graph/semantic-search?q=${encodeURIComponent(q)}&limit=12`
        );
        this.semanticHits = res.hits || [];
        this.semanticHitIds = new Set(this.semanticHits.map((h) => h.symbol.id));
        const srcLabel = res.source === "qdrant_semantic" ? "Qdrant" : "Repli SQLite";
        if (box) {
          box.innerHTML = this.semanticHits.length
            ? `<div class="meta" style="margin-bottom:4px">Source : <span class="badge ok">${srcLabel}</span> (${this.semanticHits.length} hits)</div>` +
              this.semanticHits
                .map(
                  (h, idx) => `<div class="gx-mini-item" data-gx-sem-idx="${idx}">
                    <span class="badge ok">${h.score.toFixed(2)}</span>
                    <span class="mono" style="flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap" title="${escHtml(h.symbol.qualified_name)}">${escHtml(h.symbol.name)}</span>
                    <span class="badge">${escHtml(h.symbol.repo_id)}</span>
                  </div>`
                )
                .join("")
            : '<div class="meta">Aucun résultat sémantique.</div>';
        }
        if (this.semanticHits[0]?.symbol) {
          await this.focusOrInjectSymbolObj(this.semanticHits[0].symbol);
        }
      } catch (err) {
        if (box) box.innerHTML = `<div class="meta" style="color:var(--danger)">${escHtml(err.message)}</div>`;
        this.toast(err.message, "err");
      }
    }

    async focusOrInjectSymbol(name, repoId) {
      // Cherche d'abord dans les nœuds chargés
      const found = this.nodes.find(
        (n) =>
          (n.name === name || n.qualified_name === name) &&
          (!repoId || n.repo_id === repoId)
      );
      if (found) {
        this.focusNodeById(found.id);
        return;
      }
      const project = this.getProject();
      if (!project) return;
      try {
        const params = new URLSearchParams({ name, limit: "3" });
        if (repoId) params.set("repo_id", repoId);
        const res = await this.api(`/v1/projects/${encodeURIComponent(project)}/graph/symbol?${params.toString()}`);
        const sym = (res.symbols || [])[0];
        if (sym) {
          await this.focusOrInjectSymbolObj(sym);
        } else {
          this.toast(`Symbole « ${name} » introuvable dans le graphe AST`, "info");
        }
      } catch (err) {
        this.toast(err.message, "err");
      }
    }

    async focusOrInjectSymbolObj(sym) {
      if (!sym || !sym.id) return;
      let node = this.nodeById.get(sym.id);
      if (!node) {
        // Injecte dynamiquement le symbole absent de l'échantillon initial + voisins
        const anchor = this.repoAnchors.get(sym.repo_id) || { x: 0, y: 0, z: 0 };
        node = {
          id: sym.id,
          repo_id: sym.repo_id,
          name: sym.name,
          qualified_name: sym.qualified_name,
          kind: sym.kind,
          language: sym.language,
          file_path: sym.file_path,
          start_line: sym.start_line,
          end_line: sym.end_line,
          signature: sym.signature || "",
          degree: 1,
          x: anchor.x + (Math.random() - 0.5) * 60,
          y: anchor.y + (Math.random() - 0.5) * 60,
          z: anchor.z + (Math.random() - 0.5) * 60,
          vx: 0,
          vy: 0,
          vz: 0,
          fx: null,
          fy: null,
          fz: null,
        };
        this.nodes.push(node);
        this.nodeById.set(node.id, node);
        if (this.enabledRepos) this.enabledRepos.add(node.repo_id);
        if (this.enabledKinds) this.enabledKinds.add(node.kind);
        if (this.enabledLangs) this.enabledLangs.add(node.language);
        this.alpha = Math.max(this.alpha, 0.35);
        this.updateStatusBadge();
      }
      this.focusNodeById(node.id);
    }

    focusNodeById(id) {
      const n = this.nodeById.get(id);
      if (!n) return;
      this.selectedId = n.id;
      if (this.settings.mode === "2d") {
        this.cam2d.tx = n.x;
        this.cam2d.ty = n.y;
        this.cam2d.tzoom = Math.max(this.cam2d.zoom, 1.45);
        this.cam2d.flying = true;
      } else {
        this.cam3d.tcx = n.x;
        this.cam3d.tcy = n.y;
        this.cam3d.tcz = n.z;
        this.cam3d.tdist = Math.min(this.cam3d.dist, 340);
        this.cam3d.flying = true;
      }
      this.renderDetailDrawer(n);
    }

    async renderDetailDrawer(node) {
      const drawer = document.getElementById("gxDetailDrawer");
      const body = document.getElementById("gxDetailBody");
      if (!drawer || !body) return;
      if (!node) {
        drawer.style.display = "none";
        return;
      }
      drawer.style.display = "flex";
      const col = this.nodeColor(node);
      body.innerHTML = `
        <div class="row"><span class="gx-swatch" style="background:${col}"></span><strong class="mono" style="font-size:13.5px;word-break:break-word">${escHtml(node.name)}</strong></div>
        <div class="meta mono" style="word-break:break-all">${escHtml(node.qualified_name)}</div>
        <div class="row">
          <span class="badge accent">${escHtml(node.repo_id)}</span>
          <span class="badge">${escHtml(node.kind)}</span>
          <span class="badge">${escHtml(node.language)}</span>
          <span class="badge">degré ${node.degree}</span>
          ${node.fx != null ? `<button class="sm" data-gx-unpin="${node.id}">Libérer position</button>` : ""}
        </div>
        <div class="meta mono">${escHtml(node.file_path)}:${node.start_line}-${node.end_line}</div>
        ${node.signature ? `<pre style="max-height:80px;font-size:11px">${escHtml(node.signature)}</pre>` : ""}
        <div id="gxDetailRelations" class="meta">Chargement des relations &amp; analyse d'impact…</div>`;

      const project = this.getProject();
      if (!project) return;
      try {
        const [callersRes, calleesRes, impactRes] = await Promise.all([
          this.api(`/v1/projects/${encodeURIComponent(project)}/graph/callers?symbol=${encodeURIComponent(node.name)}&limit=18`),
          this.api(`/v1/projects/${encodeURIComponent(project)}/graph/callees?symbol=${encodeURIComponent(node.name)}&limit=18`),
          this.api(`/v1/projects/${encodeURIComponent(project)}/graph/impact?target=${encodeURIComponent(node.name)}&depth=2&limit=25`),
        ]);
        if (this.selectedId !== node.id) return;

        const callers = callersRes.callers || [];
        const callees = calleesRes.callees || [];
        const impacted = impactRes.impacted_symbols || [];
        const tests = impactRes.related_tests || [];

        // Enrichit les arêtes locales si le nœud a été injecté dynamiquement
        for (const rel of callers) {
          if (rel.symbol && this.nodeById.has(rel.symbol.id) && rel.symbol.id !== node.id) {
            this.ensureEdge(rel.symbol.id, node.id, rel.edge_kind || "calls");
          }
        }
        for (const rel of callees) {
          if (rel.symbol && this.nodeById.has(rel.symbol.id) && rel.symbol.id !== node.id) {
            this.ensureEdge(node.id, rel.symbol.id, rel.edge_kind || "calls");
          }
        }

        const relBox = document.getElementById("gxDetailRelations");
        if (!relBox) return;
        const renderRelList = (list, emptyTxt) =>
          list.length
            ? list
                .map((r) => {
                  const nm = r.symbol?.name || r.target_name || "?";
                  const repo = r.symbol?.repo_id || "";
                  const badge = r.edge_kind || "calls";
                  return `<div class="gx-mini-item" data-gx-jump-name="${escHtml(nm)}" data-gx-jump-repo="${escHtml(repo)}">
                    <span class="mono" style="flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${escHtml(nm)}</span>
                    <span class="badge">${escHtml(badge)}</span>
                  </div>`;
                })
                .join("")
            : `<div class="meta">${emptyTxt}</div>`;

        relBox.innerHTML = `
          <div class="gx-sec-title">Appelants (${callers.length})</div>
          <div class="gx-rel-list">${renderRelList(callers, "Aucun appelant détecté")}</div>
          <div class="gx-sec-title">Appelés (${callees.length})</div>
          <div class="gx-rel-list">${renderRelList(callees, "Aucune cible appelée")}</div>
          <div class="gx-sec-title">Impact BFS (prof. 2) : ${impacted.length} symbole(s)</div>
          <div class="gx-sec-title">Tests liés (${tests.length})</div>
          <div class="gx-rel-list">${
            tests.length
              ? tests
                  .slice(0, 8)
                  .map(
                    (t) => `<div class="gx-mini-item" data-gx-jump-name="${escHtml(t.name)}" data-gx-jump-repo="${escHtml(t.repo_id)}">
                      <span class="mono" style="flex:1;overflow:hidden;text-overflow:ellipsis">${escHtml(t.name)}</span>
                      <span class="badge ok">test</span>
                    </div>`
                  )
                  .join("")
              : '<div class="meta">Aucun test lié</div>'
          }</div>`;
      } catch (err) {
        const relBox = document.getElementById("gxDetailRelations");
        if (relBox) relBox.textContent = `Erreur relations : ${err.message}`;
      }
    }

    ensureEdge(src, dst, kind) {
      if (!this.adj.has(src)) this.adj.set(src, new Set());
      if (!this.adj.has(dst)) this.adj.set(dst, new Set());
      if (!this.adj.get(src).has(dst)) {
        this.edges.push({ source: src, target: dst, kind });
        this.adj.get(src).add(dst);
        this.adj.get(dst).add(src);
      }
    }

    async reindexRepo(repoId, btn) {
      const project = this.getProject();
      if (!project || !repoId) return;
      if (btn) btn.disabled = true;
      this.toast(`Ré-indexation de « ${repoId} » en cours…`, "info");
      try {
        const rep = await this.api(`/v1/projects/${encodeURIComponent(project)}/graph/reindex`, {
          method: "POST",
          body: JSON.stringify({ repo_id: repoId }),
        });
        this.toast(
          `Dépôt « ${repoId} » ré-indexé (${rep.symbols_indexed} symboles, ${rep.edges_indexed} arêtes)`,
          "ok"
        );
        await this.load(true);
        this.onReindexed();
      } catch (err) {
        this.toast(err.message, "err");
      } finally {
        if (btn) btn.disabled = false;
      }
    }

    async reindexAll() {
      const project = this.getProject();
      if (!project) return;
      const btn = document.getElementById("gxBtnReindexAll");
      if (btn) btn.disabled = true;
      this.toast("Ré-indexation complète de tous les dépôts actifs…", "info");
      try {
        const batch = await this.api(`/v1/projects/${encodeURIComponent(project)}/graph/reindex`, {
          method: "POST",
          body: JSON.stringify({ all: true }),
        });
        this.toast(
          `Ré-indexation terminée : ${batch.succeeded}/${batch.total_repos} dépôt(s) OK`,
          batch.failed > 0 ? "err" : "ok"
        );
        await this.load(true);
        this.onReindexed();
      } catch (err) {
        this.toast(err.message, "err");
      } finally {
        if (btn) btn.disabled = false;
      }
    }

    exportJson() {
      if (!this.data) return;
      const visNodes = this.nodes.filter((n) => this.isNodeVisible(n));
      const visIds = new Set(visNodes.map((n) => n.id));
      const visEdges = this.edges.filter((e) => visIds.has(e.source) && visIds.has(e.target));
      const payload = {
        exported_at: new Date().toISOString(),
        project_id: this.data.project_id,
        provenance: this.data.provenance,
        repos: this.data.repos,
        nodes: visNodes.map((n) => ({
          id: n.id,
          repo_id: n.repo_id,
          name: n.name,
          qualified_name: n.qualified_name,
          kind: n.kind,
          language: n.language,
          file_path: n.file_path,
          start_line: n.start_line,
          end_line: n.end_line,
          degree: n.degree,
        })),
        edges: visEdges,
      };
      const blob = new Blob([JSON.stringify(payload, null, 2)], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = `trimtab-graph-${this.data.project_id}.json`;
      document.body.appendChild(a);
      a.click();
      a.remove();
      URL.revokeObjectURL(url);
      this.toast(`Graphe exporté (${visNodes.length} nœuds, ${visEdges.length} arêtes)`, "ok");
    }

    zoomToFit() {
      const vis = this.nodes.filter((n) => this.isNodeVisible(n));
      if (!vis.length) {
        this.cam2d = { x: 0, y: 0, zoom: 1, tx: 0, ty: 0, tzoom: 1, flying: false };
        this.cam3d.tcx = 0;
        this.cam3d.tcy = 0;
        this.cam3d.tcz = 0;
        this.cam3d.tdist = 620;
        this.cam3d.flying = true;
        return;
      }
      let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity, minZ = Infinity, maxZ = -Infinity;
      for (const n of vis) {
        if (n.x < minX) minX = n.x;
        if (n.x > maxX) maxX = n.x;
        if (n.y < minY) minY = n.y;
        if (n.y > maxY) maxY = n.y;
        if (n.z < minZ) minZ = n.z;
        if (n.z > maxZ) maxZ = n.z;
      }
      const cx = (minX + maxX) / 2;
      const cy = (minY + maxY) / 2;
      const cz = (minZ + maxZ) / 2;
      const spanX = Math.max(80, maxX - minX + 120);
      const spanY = Math.max(80, maxY - minY + 120);
      const w = this.width || 800;
      const h = this.height || 520;

      if (this.settings.mode === "2d") {
        const z = Math.min(2.2, Math.max(0.14, Math.min(w / spanX, h / spanY) * 0.88));
        this.cam2d.tx = cx;
        this.cam2d.ty = cy;
        this.cam2d.tzoom = z;
        this.cam2d.flying = true;
      } else {
        const span = Math.max(spanX, spanY, maxZ - minZ + 120);
        this.cam3d.tcx = cx;
        this.cam3d.tcy = cy;
        this.cam3d.tcz = cz;
        this.cam3d.tdist = Math.min(2200, Math.max(260, span * 1.45));
        this.cam3d.flying = true;
      }
    }

    /* ---------------- Moteur Physique Force-Directed (Spatial Grid O(N)) ---------------- */
    stepPhysics() {
      if (this.alpha < 0.0025 && !this.draggingNode) return;
      const nodes = this.nodes;
      const nLen = nodes.length;
      if (nLen === 0) return;

      const is3d = this.settings.mode === "3d";
      const repStrength = 190 * (this.settings.repulsion || 1.0);
      const linkDist = this.settings.linkDistance || 68;
      const centerK = 0.014 * (this.settings.centerForce || 0.2);
      const clusterK = 0.022;
      const damping = 0.78;
      const dt = Math.min(1, this.alpha + 0.12);

      // 1. Répulsion via grille spatiale O(N) (évite O(N²) sur 3000 nœuds)
      const cellSize = Math.max(64, linkDist * 1.35);
      const grid = new Map();
      for (let i = 0; i < nLen; i++) {
        const n = nodes[i];
        if (!this.isNodeVisible(n)) continue;
        const gx = Math.floor(n.x / cellSize);
        const gy = Math.floor(n.y / cellSize);
        const key = `${gx},${gy}`;
        let bucket = grid.get(key);
        if (!bucket) {
          bucket = [];
          grid.set(key, bucket);
        }
        bucket.push(n);
      }

      const maxCellDistSq = (cellSize * 1.8) * (cellSize * 1.8);
      for (let i = 0; i < nLen; i++) {
        const a = nodes[i];
        if (!this.isNodeVisible(a) || a.fx != null) continue;
        const gx = Math.floor(a.x / cellSize);
        const gy = Math.floor(a.y / cellSize);
        let fx = 0, fy = 0, fz = 0;

        for (let dx = -1; dx <= 1; dx++) {
          for (let dy = -1; dy <= 1; dy++) {
            const bucket = grid.get(`${gx + dx},${gy + dy}`);
            if (!bucket) continue;
            const bLen = Math.min(bucket.length, 48);
            for (let j = 0; j < bLen; j++) {
              const b = bucket[j];
              if (b.id === a.id) continue;
              const rx = a.x - b.x;
              const ry = a.y - b.y;
              const rz = is3d ? a.z - b.z : 0;
              const dSq = rx * rx + ry * ry + rz * rz + 18;
              if (dSq > maxCellDistSq) continue;
              const f = repStrength / dSq;
              fx += rx * f;
              fy += ry * f;
              if (is3d) fz += rz * f;
            }
          }
        }

        // Attraction douce vers l'ancre d'amas du dépôt + gravité centrale
        const anchor = this.repoAnchors.get(a.repo_id);
        if (anchor) {
          const ax = is3d ? anchor.x3 : anchor.x;
          const ay = is3d ? anchor.y3 : anchor.y;
          const az = is3d ? anchor.z3 : 0;
          fx += (ax - a.x) * clusterK;
          fy += (ay - a.y) * clusterK;
          if (is3d) fz += (az - a.z) * clusterK;
        }
        fx += -a.x * centerK;
        fy += -a.y * centerK;
        if (is3d) fz += -a.z * centerK;

        a.vx = (a.vx + fx * dt) * damping;
        a.vy = (a.vy + fy * dt) * damping;
        if (is3d) a.vz = (a.vz + fz * dt) * damping;
      }

      // 2. Ressorts sur les arêtes
      const kEdge = 0.042 * dt;
      for (let i = 0; i < this.edges.length; i++) {
        const e = this.edges[i];
        const s = this.nodeById.get(e.source);
        const t = this.nodeById.get(e.target);
        if (!s || !t || !this.isNodeVisible(s) || !this.isNodeVisible(t)) continue;
        const dx = t.x - s.x;
        const dy = t.y - s.y;
        const dz = is3d ? t.z - s.z : 0;
        const dist = Math.sqrt(dx * dx + dy * dy + dz * dz) || 1;
        const diff = (dist - linkDist) / dist;
        const pull = diff * kEdge;
        if (s.fx == null) {
          s.vx += dx * pull;
          s.vy += dy * pull;
          if (is3d) s.vz += dz * pull;
        }
        if (t.fx == null) {
          t.vx -= dx * pull;
          t.vy -= dy * pull;
          if (is3d) t.vz -= dz * pull;
        }
      }

      // 3. Intégration bornée
      const maxStep = 24;
      for (let i = 0; i < nLen; i++) {
        const n = nodes[i];
        if (!this.isNodeVisible(n)) continue;
        if (n.fx != null) {
          n.x = n.fx;
          n.y = n.fy;
          if (is3d && n.fz != null) n.z = n.fz;
          n.vx = 0;
          n.vy = 0;
          n.vz = 0;
        } else {
          n.x += Math.max(-maxStep, Math.min(maxStep, n.vx));
          n.y += Math.max(-maxStep, Math.min(maxStep, n.vy));
          if (is3d) n.z += Math.max(-maxStep, Math.min(maxStep, n.vz));
        }
      }

      this.alpha *= 0.986;
    }

    stepCamera() {
      if (this.cam2d.flying) {
        this.cam2d.x += (this.cam2d.tx - this.cam2d.x) * 0.16;
        this.cam2d.y += (this.cam2d.ty - this.cam2d.y) * 0.16;
        this.cam2d.zoom += (this.cam2d.tzoom - this.cam2d.zoom) * 0.16;
        if (
          Math.abs(this.cam2d.tx - this.cam2d.x) < 0.4 &&
          Math.abs(this.cam2d.ty - this.cam2d.y) < 0.4 &&
          Math.abs(this.cam2d.tzoom - this.cam2d.zoom) < 0.004
        ) {
          this.cam2d.flying = false;
        }
      }
      if (this.cam3d.flying) {
        this.cam3d.cx += (this.cam3d.tcx - this.cam3d.cx) * 0.15;
        this.cam3d.cy += (this.cam3d.tcy - this.cam3d.cy) * 0.15;
        this.cam3d.cz += (this.cam3d.tcz - this.cam3d.cz) * 0.15;
        this.cam3d.dist += (this.cam3d.tdist - this.cam3d.dist) * 0.15;
        if (
          Math.abs(this.cam3d.tcx - this.cam3d.cx) < 0.4 &&
          Math.abs(this.cam3d.tcy - this.cam3d.cy) < 0.4 &&
          Math.abs(this.cam3d.tdist - this.cam3d.dist) < 0.5
        ) {
          this.cam3d.flying = false;
        }
      }
    }

    /* ---------------- Projection 2D & 3D ---------------- */
    worldToScreen2d(wx, wy) {
      return {
        sx: (wx - this.cam2d.x) * this.cam2d.zoom + this.width / 2,
        sy: (wy - this.cam2d.y) * this.cam2d.zoom + this.height / 2,
      };
    }

    screenToWorld2d(sx, sy) {
      return {
        wx: (sx - this.width / 2) / this.cam2d.zoom + this.cam2d.x,
        wy: (sy - this.height / 2) / this.cam2d.zoom + this.cam2d.y,
      };
    }

    project3d(wx, wy, wz) {
      const dx = wx - this.cam3d.cx;
      const dy = wy - this.cam3d.cy;
      const dz = wz - this.cam3d.cz;
      const cy = Math.cos(this.cam3d.yaw);
      const sy = Math.sin(this.cam3d.yaw);
      const cp = Math.cos(this.cam3d.pitch);
      const sp = Math.sin(this.cam3d.pitch);

      // Rotation yaw (autour Y) puis pitch (autour X)
      const x1 = dx * cy - dz * sy;
      const z1 = dx * sy + dz * cy;
      const y2 = dy * cp - z1 * sp;
      const z2 = dy * sp + z1 * cp;

      const fov = Math.min(this.width || 800, this.height || 520) * 0.95;
      const zCam = z2 + this.cam3d.dist;
      if (zCam < 20) return null;
      const scale = fov / zCam;
      return {
        sx: this.width / 2 + x1 * scale,
        sy: this.height / 2 + y2 * scale,
        scale,
        depth: zCam,
      };
    }

    /* ---------------- Rendu Canvas 2D / 3D ---------------- */
    draw() {
      if (!this.ctx || !this.width || !this.height) return;
      const ctx = this.ctx;
      const light = isLightTheme();
      const bg = light ? "#f4f7fb" : "#080c13";
      const fg = light ? "#0f172a" : "#e8eef7";
      const muted = light ? "#64748b" : "#889bb5";

      ctx.save();
      ctx.scale(this.dpr, this.dpr);
      ctx.fillStyle = bg;
      ctx.fillRect(0, 0, this.width, this.height);

      // Grille de fond subtile
      this.drawBackgroundGrid(ctx, light);

      const is3d = this.settings.mode === "3d";
      const focusId = this.hoveredId ?? this.selectedId;
      const focusNeighbors = focusId != null ? this.adj.get(focusId) || new Set() : null;
      const hasSearch = this.liveSearch.length > 0;

      // Projette tous les nœuds visibles et calcule les centroïdes d'amas par dépôt
      const projected = new Map();
      const repoCentroids = new Map(); // repo_id -> { sx, sy, minSy, count }
      this.screenCache = [];

      for (const n of this.nodes) {
        if (!this.isNodeVisible(n)) continue;
        let sx, sy, scale, depth;
        if (is3d) {
          const p = this.project3d(n.x, n.y, n.z);
          if (!p) continue;
          sx = p.sx;
          sy = p.sy;
          scale = p.scale;
          depth = p.depth;
        } else {
          const p = this.worldToScreen2d(n.x, n.y);
          sx = p.sx;
          sy = p.sy;
          scale = this.cam2d.zoom;
          depth = 0;
        }
        const baseR = (3.4 + Math.min(8.5, Math.log1p(n.degree) * 2.1)) * (this.settings.nodeScale || 1.0);
        const sr = Math.max(1.8, Math.min(28, baseR * Math.pow(scale, is3d ? 0.85 : 0.72)));
        const item = { node: n, sx, sy, sr, scale, depth };
        projected.set(n.id, item);
        this.screenCache.push(item);

        let rc = repoCentroids.get(n.repo_id);
        if (!rc) {
          rc = { sx: 0, sy: 0, minSy: sy, count: 0 };
          repoCentroids.set(n.repo_id, rc);
        }
        rc.sx += sx;
        rc.sy += sy;
        if (sy - sr < rc.minSy) rc.minSy = sy - sr;
        rc.count += 1;
      }

      // Halos d'amas par dépôt (2D uniquement pour rester aérien en 3D)
      if (!is3d && repoCentroids.size > 0) {
        for (const [rid, rc] of repoCentroids.entries()) {
          const cx = rc.sx / rc.count;
          const cy = rc.sy / rc.count;
          const rad = Math.max(48, Math.min(260, Math.sqrt(rc.count) * 22 * this.cam2d.zoom));
          const col = this.repoColor(rid);
          ctx.save();
          ctx.globalAlpha = light ? 0.07 : 0.08;
          ctx.fillStyle = col;
          ctx.beginPath();
          ctx.arc(cx, cy, rad, 0, Math.PI * 2);
          ctx.fill();
          ctx.restore();
        }
      }

      // 1. Arêtes
      const ew = this.settings.edgeWidth || 1.0;
      const showArrows = Boolean(this.settings.showArrows);
      for (let i = 0; i < this.edges.length; i++) {
        const e = this.edges[i];
        const a = projected.get(e.source);
        const b = projected.get(e.target);
        if (!a || !b) continue;
        // Culling hors viewport
        if (
          (a.sx < -40 && b.sx < -40) ||
          (a.sx > this.width + 40 && b.sx > this.width + 40) ||
          (a.sy < -40 && b.sy < -40) ||
          (a.sy > this.height + 40 && b.sy > this.height + 40)
        ) {
          continue;
        }
        const isHi = focusId != null && (e.source === focusId || e.target === focusId);
        let alpha = isHi ? 0.88 : focusId != null ? 0.07 : light ? 0.24 : 0.22;
        if (is3d && !isHi) {
          const depthFade = Math.max(0.18, Math.min(1, 560 / ((a.depth + b.depth) * 0.5)));
          alpha *= depthFade;
        }
        ctx.strokeStyle = isHi ? "#38bdf8" : light ? "#64748b" : "#475569";
        ctx.globalAlpha = alpha;
        ctx.lineWidth = isHi ? Math.max(1.6, ew * 1.6) : Math.max(0.45, ew * 0.85);
        ctx.beginPath();
        ctx.moveTo(a.sx, a.sy);
        ctx.lineTo(b.sx, b.sy);
        ctx.stroke();

        // Flèche directionnelle
        if (showArrows && (isHi || (this.edges.length <= 1600 && (a.scale > 0.62 || is3d)))) {
          const dx = b.sx - a.sx;
          const dy = b.sy - a.sy;
          const len = Math.hypot(dx, dy);
          if (len > b.sr + 8) {
            const ux = dx / len;
            const uy = dy / len;
            const tipX = b.sx - ux * (b.sr + 2);
            const tipY = b.sy - uy * (b.sr + 2);
            const head = isHi ? 7.5 : 5.2;
            ctx.fillStyle = ctx.strokeStyle;
            ctx.beginPath();
            ctx.moveTo(tipX, tipY);
            ctx.lineTo(tipX - ux * head - uy * (head * 0.48), tipY - uy * head + ux * (head * 0.48));
            ctx.lineTo(tipX - ux * head + uy * (head * 0.48), tipY - uy * head - ux * (head * 0.48));
            ctx.closePath();
            ctx.fill();
          }
        }
      }
      ctx.globalAlpha = 1;

      // 2. Nœuds (tri Z décroissant en 3D pour algorithme du peintre)
      if (is3d) {
        this.screenCache.sort((a, b) => b.depth - a.depth);
      }

      const showZoomLabels = Boolean(this.settings.labelsOnZoom);
      ctx.font = "11px ui-monospace, SFMono-Regular, Menlo, Consolas, monospace";

      for (let i = 0; i < this.screenCache.length; i++) {
        const it = this.screenCache[i];
        const n = it.node;
        if (it.sx < -30 || it.sx > this.width + 30 || it.sy < -30 || it.sy > this.height + 30) continue;

        const isSel = n.id === this.selectedId;
        const isHov = n.id === this.hoveredId;
        const isSem = this.semanticHitIds.has(n.id);
        const isNeighbor = focusNeighbors ? focusNeighbors.has(n.id) : false;
        const isMatch = !hasSearch || this.isNodeSearchMatch(n);

        let alpha = 1.0;
        if (focusId != null && !isSel && !isHov && !isNeighbor) alpha = 0.13;
        if (hasSearch && !isMatch && !isSel && !isHov) alpha = Math.min(alpha, 0.14);
        if (is3d && !isSel && !isHov && !isSem) {
          alpha *= Math.max(0.28, Math.min(1, 680 / it.depth));
        }

        const col = this.nodeColor(n);
        ctx.save();
        ctx.globalAlpha = alpha;

        // Halo lumineux pour hit sémantique ou sélection
        if (isSem || isSel || isHov) {
          ctx.beginPath();
          ctx.arc(it.sx, it.sy, it.sr + (isSem ? 6.5 : 4.5), 0, Math.PI * 2);
          ctx.fillStyle = isSem ? "rgba(34, 197, 94, 0.30)" : "rgba(56, 189, 248, 0.28)";
          ctx.fill();
        }

        // Corps du nœud (sphère ombrée en 3D, disque net en 2D)
        if (is3d && it.sr >= 3.2) {
          const grad = ctx.createRadialGradient(
            it.sx - it.sr * 0.32,
            it.sy - it.sr * 0.32,
            it.sr * 0.12,
            it.sx,
            it.sy,
            it.sr
          );
          grad.addColorStop(0, "#ffffff");
          grad.addColorStop(0.32, col);
          grad.addColorStop(1, light ? "#1e293b" : "#0b1220");
          ctx.fillStyle = grad;
        } else {
          ctx.fillStyle = col;
        }
        ctx.beginPath();
        ctx.arc(it.sx, it.sy, it.sr, 0, Math.PI * 2);
        ctx.fill();

        // Contour si fixé, sélectionné ou survolé
        if (isSel || isHov || n.fx != null) {
          ctx.lineWidth = isSel ? 2.2 : 1.5;
          ctx.strokeStyle = isSel ? "#ffffff" : n.fx != null ? "#f59e0b" : "#38bdf8";
          ctx.stroke();
        }

        // Libellé contextuel
        const wantLabel =
          isSel ||
          isHov ||
          isSem ||
          (focusId != null && isNeighbor && it.scale > 0.55) ||
          (showZoomLabels &&
            ((it.scale > 1.25 && it.sr > 3.2) ||
              (it.scale > 0.72 && n.degree >= 6) ||
              (hasSearch && isMatch)));

        if (wantLabel) {
          ctx.fillStyle = fg;
          ctx.globalAlpha = isSel || isHov || isSem ? 1.0 : Math.min(0.92, alpha);
          ctx.fillText(n.name.slice(0, 28), it.sx + it.sr + 4, it.sy + 3.5);
        }
        ctx.restore();
      }

      // 3. Libellés des amas par dépôt au-dessus de chaque cluster
      ctx.font = "600 11.5px Inter, system-ui, sans-serif";
      for (const [rid, rc] of repoCentroids.entries()) {
        const cx = rc.sx / rc.count;
        const labelY = Math.max(20, Math.min(this.height - 14, rc.minSy - 10));
        if (cx < -80 || cx > this.width + 80) continue;
        const txt = `${rid} (${rc.count})`;
        const tw = ctx.measureText(txt).width;
        const col = this.repoColor(rid);
        ctx.save();
        ctx.fillStyle = light ? "rgba(255,255,255,0.86)" : "rgba(15,23,38,0.84)";
        ctx.strokeStyle = col;
        ctx.lineWidth = 1.2;
        const bx = cx - tw / 2 - 8;
        const by = labelY - 12;
        ctx.beginPath();
        ctx.roundRect(bx, by, tw + 16, 19, 9);
        ctx.fill();
        ctx.stroke();
        ctx.fillStyle = fg;
        ctx.textAlign = "center";
        ctx.fillText(txt, cx, labelY + 1.5);
        ctx.restore();
      }

      // État vide
      if (this.screenCache.length === 0) {
        ctx.fillStyle = muted;
        ctx.font = "13px Inter, system-ui, sans-serif";
        ctx.textAlign = "center";
        ctx.fillText(
          "Aucun symbole visible — ajustez les filtres ou lancez une ré-indexation ci-dessus.",
          this.width / 2,
          this.height / 2
        );
      }

      ctx.restore();
    }

    drawBackgroundGrid(ctx, light) {
      ctx.save();
      if (this.settings.mode === "3d") {
        // Anneau orbital 3D subtil pour repère spatial
        ctx.strokeStyle = light ? "rgba(15,23,42,0.08)" : "rgba(148,163,184,0.08)";
        ctx.lineWidth = 1;
        const steps = 48;
        const rad = 260;
        ctx.beginPath();
        let started = false;
        for (let i = 0; i <= steps; i++) {
          const a = (i / steps) * Math.PI * 2;
          const p = this.project3d(Math.cos(a) * rad, 0, Math.sin(a) * rad);
          if (!p) continue;
          if (!started) {
            ctx.moveTo(p.sx, p.sy);
            started = true;
          } else {
            ctx.lineTo(p.sx, p.sy);
          }
        }
        ctx.stroke();
      } else {
        const step = Math.max(28, 60 * this.cam2d.zoom);
        if (step >= 24 && step <= 180) {
          ctx.strokeStyle = light ? "rgba(15,23,42,0.045)" : "rgba(148,163,184,0.045)";
          ctx.lineWidth = 1;
          const ox = ((-this.cam2d.x * this.cam2d.zoom + this.width / 2) % step + step) % step;
          const oy = ((-this.cam2d.y * this.cam2d.zoom + this.height / 2) % step + step) % step;
          ctx.beginPath();
          for (let x = ox; x < this.width; x += step) {
            ctx.moveTo(x, 0);
            ctx.lineTo(x, this.height);
          }
          for (let y = oy; y < this.height; y += step) {
            ctx.moveTo(0, y);
            ctx.lineTo(this.width, y);
          }
          ctx.stroke();
        }
      }
      ctx.restore();
    }

    /* ---------------- Interactions Souris ---------------- */
    canvasCoords(e) {
      const rect = this.canvas.getBoundingClientRect();
      return { x: e.clientX - rect.left, y: e.clientY - rect.top };
    }

    hitTest(mx, my) {
      // Parcours inverse pour cliquer le nœud le plus proche (au premier plan)
      for (let i = this.screenCache.length - 1; i >= 0; i--) {
        const it = this.screenCache[i];
        const hitR = Math.max(it.sr + 4, 8);
        const dx = mx - it.sx;
        const dy = my - it.sy;
        if (dx * dx + dy * dy <= hitR * hitR) return it;
      }
      return null;
    }

    onMouseDown(e) {
      const pos = this.canvasCoords(e);
      this.pointerDown = true;
      this.movedSinceDown = false;
      this.lastPtr = pos;
      this.downPtr = pos;
      this.cam2d.flying = false;
      this.cam3d.flying = false;

      const hit = this.hitTest(pos.x, pos.y);
      if (hit && e.button === 0) {
        this.draggingNode = hit.node;
        this.draggingNodeDepth = hit.depth;
        this.pointerMode = "node";
        this.canvas.style.cursor = "grabbing";
      } else if (this.settings.mode === "3d") {
        this.pointerMode = e.button === 2 || e.shiftKey ? "pan3d" : "orbit";
        this.canvas.style.cursor = "grabbing";
      } else {
        this.pointerMode = "pan2d";
        this.canvas.style.cursor = "grabbing";
      }
    }

    onMouseMove(e) {
      if (!this.canvas) return;
      const rect = this.canvas.getBoundingClientRect();
      const inside =
        e.clientX >= rect.left &&
        e.clientX <= rect.right &&
        e.clientY >= rect.top &&
        e.clientY <= rect.bottom;
      const pos = { x: e.clientX - rect.left, y: e.clientY - rect.top };

      if (!this.pointerDown) {
        if (!inside) {
          this.hoveredId = null;
          this.hideTooltip();
          return;
        }
        const hit = this.hitTest(pos.x, pos.y);
        this.hoveredId = hit ? hit.node.id : null;
        this.canvas.style.cursor = hit ? "pointer" : "grab";
        if (hit) {
          this.showTooltip(hit.node, pos.x, pos.y);
        } else {
          this.hideTooltip();
        }
        return;
      }

      const dx = pos.x - this.lastPtr.x;
      const dy = pos.y - this.lastPtr.y;
      if (Math.hypot(pos.x - this.downPtr.x, pos.y - this.downPtr.y) > 4) {
        this.movedSinceDown = true;
      }
      this.lastPtr = pos;

      if (this.pointerMode === "node" && this.draggingNode) {
        if (this.settings.mode === "2d") {
          const w = this.screenToWorld2d(pos.x, pos.y);
          this.draggingNode.x = w.wx;
          this.draggingNode.y = w.wy;
          this.draggingNode.fx = w.wx;
          this.draggingNode.fy = w.wy;
        } else {
          // Déplace dans le plan caméra 3D
          const fov = Math.min(this.width || 800, this.height || 520) * 0.95;
          const k = (this.draggingNodeDepth || this.cam3d.dist) / fov;
          const cy = Math.cos(this.cam3d.yaw);
          const sy = Math.sin(this.cam3d.yaw);
          this.draggingNode.x += dx * k * cy;
          this.draggingNode.z -= dx * k * sy;
          this.draggingNode.y += dy * k;
          this.draggingNode.fx = this.draggingNode.x;
          this.draggingNode.fy = this.draggingNode.y;
          this.draggingNode.fz = this.draggingNode.z;
        }
        this.alpha = Math.max(this.alpha, 0.28);
      } else if (this.pointerMode === "pan2d") {
        this.cam2d.x -= dx / this.cam2d.zoom;
        this.cam2d.y -= dy / this.cam2d.zoom;
      } else if (this.pointerMode === "orbit") {
        this.cam3d.yaw += dx * 0.0075;
        this.cam3d.pitch = Math.max(-1.45, Math.min(1.45, this.cam3d.pitch + dy * 0.0075));
      } else if (this.pointerMode === "pan3d") {
        const k = this.cam3d.dist * 0.0014;
        const cy = Math.cos(this.cam3d.yaw);
        const sy = Math.sin(this.cam3d.yaw);
        this.cam3d.cx -= dx * k * cy;
        this.cam3d.cz += dx * k * sy;
        this.cam3d.cy -= dy * k;
      }
    }

    onMouseUp() {
      if (!this.pointerDown) return;
      if (this.pointerMode === "node" && this.draggingNode && !this.movedSinceDown) {
        // Simple clic sur un nœud : centrer la caméra + ouvrir la fiche détail
        this.focusNodeById(this.draggingNode.id);
      }
      this.pointerDown = false;
      this.draggingNode = null;
      this.pointerMode = null;
      if (this.canvas) this.canvas.style.cursor = "grab";
    }

    onDoubleClick(e) {
      const pos = this.canvasCoords(e);
      const hit = this.hitTest(pos.x, pos.y);
      if (hit && hit.node.fx != null) {
        hit.node.fx = null;
        hit.node.fy = null;
        hit.node.fz = null;
        this.alpha = Math.max(this.alpha, 0.35);
        this.toast(`Position de « ${hit.node.name} » libérée`, "info");
      }
    }

    onWheel(e) {
      e.preventDefault();
      const factor = e.deltaY < 0 ? 1.13 : 0.885;
      if (this.settings.mode === "2d") {
        const pos = this.canvasCoords(e);
        const before = this.screenToWorld2d(pos.x, pos.y);
        this.cam2d.zoom = Math.max(0.08, Math.min(8.0, this.cam2d.zoom * factor));
        const after = this.screenToWorld2d(pos.x, pos.y);
        this.cam2d.x += before.wx - after.wx;
        this.cam2d.y += before.wy - after.wy;
        this.cam2d.flying = false;
      } else {
        this.cam3d.dist = Math.max(90, Math.min(3200, this.cam3d.dist / factor));
        this.cam3d.flying = false;
      }
    }

    showTooltip(n, x, y) {
      if (!this.tooltip) return;
      this.tooltip.style.display = "block";
      this.tooltip.style.left = `${Math.min((this.width || 600) - 240, x + 14)}px`;
      this.tooltip.style.top = `${Math.max(8, y - 10)}px`;
      this.tooltip.innerHTML = `
        <div class="mono"><strong>${escHtml(n.name)}</strong></div>
        <div class="meta">${escHtml(n.repo_id)} • ${escHtml(n.kind)} • ${escHtml(n.language)} • deg ${n.degree}</div>
        <div class="meta mono">${escHtml(n.file_path)}:${n.start_line}</div>`;
    }

    hideTooltip() {
      if (this.tooltip) this.tooltip.style.display = "none";
    }
  }

  window.TrimtabGraphExplorer = ObsidianGraphExplorer;
})();
