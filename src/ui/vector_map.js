/* Trimtab V1.4 — Carte Vectorielle Nouvelle Génération (PCA <-> UMAP 2D/3D morphing, k-NN cosinus, KDE/Hulls, Bi-Espace, Live Query Beacon, WebGL2/WebGPU 60fps, 0 CDN) */
import {
  KIND_COLORS,
  LANG_COLORS,
  LabelCollisionGrid,
  PinchTracker,
  clip,
  computeDensityContours,
  computeLodLevel,
  computeSmoothHull,
  deterministicColor,
  easeInOutCubic,
  escHtml,
  fitOrbitCamera,
  fmtNum,
  fmtScore,
  isLightTheme,
  parseColorToRgba,
  plural,
} from "/assets/math-viz.js";
import { UnifiedVizRenderer } from "/assets/render-engine.js";

const WORLD_SCALE = 360.0;
// Place prise hors des barres de la carte : barre du haut, marges entre panneaux, aide sous la scène.
const STAGE_MARGIN_PX = 161;

export class VectorMapExplorer {
  constructor(deps) {
    this.api = deps.api;
    this.toast = deps.toast;
    this.getProject = deps.getProject;
    this.onOpenNote = deps.onOpenNote || (() => {});
    this.onJumpToGraph = deps.onJumpToGraph || (() => {});

    this.projectId = null;
    this.scope = "code"; // code | docs | bi
    this.projection = "umap"; // pca | umap
    this.dims = 2; // 2 | 3
    this.sampleLimit = 1500;
    this.filterGroup = "";
    this.colorBy = "community"; // community | group | language | kind | twins
    this.showKnnEdges = true;
    this.showContours = true;
    this.isolatedCluster = null;

    this.data = null;
    this.points = [];
    this.pointById = new Map();
    this.pointIdxBySymbolId = new Map();
    this.communityById = new Map();
    this.knnEdges = [];
    this.biLinks = [];

    // Morphing fluide PCA <-> UMAP
    this.morph = { active: false, startTs: 0, duration: 520, fromProj: "pca", toProj: "umap" };

    // Télescope Sémantique (Live Query Beacon)
    this.beacon = null; // { pca_pos, umap_pos, coherence, query, source, code_hits, doc_hits }
    this.highlightedHits = new Map();

    // Interactions & Caméras
    this.hoveredIdx = -1;
    this.selectedIdx = -1;
    this.pointerDown = false;
    this.pointerMode = "pan2d";
    this.lastPtr = { x: 0, y: 0 };
    this.downPtr = { x: 0, y: 0 };
    this.movedSinceDown = false;

    this.cam2d = { x: 0, y: 0, zoom: 1.0, tx: 0, ty: 0, tzoom: 1.0, flying: false };
    this.cam3d = {
      yaw: 0.52,
      pitch: 0.28,
      dist: 760,
      cx: 0,
      cy: 0,
      cz: 0,
      tcx: 0,
      tcy: 0,
      tcz: 0,
      tdist: 760,
      flying: false,
    };

    this.width = 800;
    this.height = 460;
    this.dpr = 1;
    this.running = false;
    this.rafId = null;
    this.loadSeq = 0;
    this.gpuDirty = true;
    this.posArr = new Float32Array(0);
    this.fpsStats = { frames: 0, lastTs: 0, fps: 60 };
    this._lastLight = null;

    this.canvas = document.getElementById("vmCanvas");
    this.canvasWrap = this.canvas ? this.canvas.parentElement : null;
    this.overlayCanvas = document.getElementById("vmOverlayCanvas");
    this.overlayCtx = this.overlayCanvas ? this.overlayCanvas.getContext("2d") : null;
    this.tooltip = document.getElementById("vmTooltip");

    this.renderer = this.canvas
      ? new UnifiedVizRenderer(this.canvas, { tryWebGpu: true })
      : null;

    this.bindUi();
  }

  pointCategoryKey(p) {
    if (this.colorBy === "community") return String(p.community_id ?? 0);
    if (this.colorBy === "language") return p.language || "inconnu";
    if (this.colorBy === "kind") return p.kind || (p.is_doc ? "note" : "autre");
    if (this.colorBy === "folder") {
      return (p.file_path || "").split("/")[0] || "racine";
    }
    if (this.colorBy === "twins") {
      if (p.is_doc) return p.twin_score >= 0.48 ? "Doc liée" : "Doc orpheline";
      return p.twin_score >= 0.48 ? "Code documenté" : "Code non documenté";
    }
    return p.group || "default";
  }

  categoryLabel(key) {
    if (this.colorBy === "community") {
      const c = this.communityById.get(Number(key));
      return c ? c.llm_label || c.auto_label : `Territoire #${key}`;
    }
    return key;
  }

  categoryColor(key) {
    const light = isLightTheme();
    if (this.colorBy === "twins") {
      if (key === "Doc liée") return "#a78bfa";
      if (key === "Code documenté") return "#22c55e";
      if (key === "Doc orpheline") return "#f59e0b";
      return "#ef4444";
    }
    if (this.colorBy === "community") return deterministicColor(`vcomm:${key}`, light);
    if (this.colorBy === "kind") return KIND_COLORS[key] || deterministicColor(`kind:${key}`, light);
    if (this.colorBy === "language") return LANG_COLORS[key] || deterministicColor(`lang:${key}`, light);
    return deterministicColor(`cat:${key}`, light);
  }

  bindUi() {
    if (!this.canvasWrap) return;
    const byId = (id) => document.getElementById(id);

    byId("vmScopeCode")?.addEventListener("click", () => this.setScope("code"));
    byId("vmScopeDocs")?.addEventListener("click", () => this.setScope("docs"));
    byId("vmScopeBi")?.addEventListener("click", () => this.setScope("bi"));

    byId("vmProjUmap")?.addEventListener("click", () => this.setProjection("umap"));
    byId("vmProjPca")?.addEventListener("click", () => this.setProjection("pca"));
    byId("vmDims2")?.addEventListener("click", () => this.setDims(2));
    byId("vmDims3")?.addEventListener("click", () => this.setDims(3));

    byId("vmGroupFilter")?.addEventListener("change", (e) => {
      this.filterGroup = e.target.value || "";
      this.load(true);
    });
    byId("vmSampleLimit")?.addEventListener("change", (e) => {
      this.sampleLimit = Number(e.target.value) || 1500;
      this.load(true);
    });
    byId("vmColorBy")?.addEventListener("change", (e) => {
      this.colorBy = e.target.value || "community";
      this.isolatedCluster = null;
      this.gpuDirty = true;
      this.renderLegend();
    });
    byId("vmShowKnn")?.addEventListener("change", (e) => {
      this.showKnnEdges = Boolean(e.target.checked);
      this.gpuDirty = true;
    });
    byId("vmShowContours")?.addEventListener("change", (e) => {
      this.showContours = Boolean(e.target.checked);
    });
    byId("vmBtnEnrichLlm")?.addEventListener("click", () => this.enrichCommunitiesLlm());
    byId("vmBtnFit")?.addEventListener("click", () => this.zoomToFit());
    byId("vmBtnReload")?.addEventListener("click", () => this.load(true));

    // Télescope Sémantique (Live Query Beacon)
    const runBeacon = () => this.runLiveQueryBeacon();
    byId("vmBtnQuery")?.addEventListener("click", runBeacon);
    byId("vmQueryInput")?.addEventListener("keydown", (e) => {
      if (e.key === "Enter") runBeacon();
    });
    byId("vmBtnQueryClear")?.addEventListener("click", () => {
      const inp = byId("vmQueryInput");
      if (inp) inp.value = "";
      this.beacon = null;
      this.highlightedHits.clear();
      this.gpuDirty = true;
      const strip = byId("vmSemanticHits");
      if (strip) strip.innerHTML = "";
    });

    const root = byId("vmRoot");
    root?.addEventListener("click", (e) => {
      const leg = e.target.closest("[data-vm-cluster]");
      if (leg) {
        const cid = leg.dataset.vmCluster;
        this.isolatedCluster = this.isolatedCluster === cid ? null : cid;
        this.gpuDirty = true;
        this.renderLegend();
        return;
      }
      const focusIdxBtn = e.target.closest("[data-vm-focus-idx]");
      if (focusIdxBtn) {
        this.focusPointIdx(Number(focusIdxBtn.dataset.vmFocusIdx));
        return;
      }
      const focusPid = e.target.closest("[data-vm-focus-id]");
      if (focusPid) {
        const idx = this.pointById.get(focusPid.dataset.vmFocusId);
        if (idx != null) this.focusPointIdx(idx);
        return;
      }
      const readBtn = e.target.closest("[data-vm-read-note]");
      if (readBtn) {
        this.onOpenNote(readBtn.dataset.vmVaultId || "", readBtn.dataset.vmReadNote);
        return;
      }
      const jumpGraph = e.target.closest("[data-vm-jump-graph]");
      if (jumpGraph) {
        this.onJumpToGraph(jumpGraph.dataset.vmJumpGraph, jumpGraph.dataset.vmJumpRepo || null);
      }
    });

    // Pointeur (souris, stylet, doigt) : un doigt déplace ou fait tourner la vue, deux doigts zooment.
    this.pinch = new PinchTracker();
    this.canvasWrap.addEventListener("contextmenu", (e) => e.preventDefault());
    this.canvasWrap.addEventListener("pointerdown", (e) => {
      if (e.target.closest(".vm-legend-wrap")) return; // la légende garde ses propres clics
      this.onPointerDown(e);
    });
    window.addEventListener("pointermove", (e) => this.onPointerMove(e));
    window.addEventListener("pointerup", (e) => this.onPointerUp(e));
    window.addEventListener("pointercancel", (e) => this.onPointerUp(e));
    this.canvasWrap.addEventListener("wheel", (e) => this.onWheel(e), { passive: false });
    window.addEventListener("resize", () => this.fitStage());

    // Les barres grandissent avec les résultats du télescope ou les compteurs du bi-espace :
    // la scène se réajuste pour que le nuage reste entièrement visible.
    this.chromeEls = [root?.querySelector(".gx-toolbar"), byId("vmQueryInput")?.closest(".panel")].filter(Boolean);
    if (typeof ResizeObserver === "function") {
      const observer = new ResizeObserver(() => this.fitStage());
      this.chromeEls.forEach((el) => observer.observe(el));
    }
  }

  /** Donne à la scène la hauteur restée libre sous les barres de la carte, puis ajuste le canevas. */
  fitStage() {
    if (!this.canvasWrap) return;
    const chrome = (this.chromeEls || []).reduce((sum, el) => sum + el.offsetHeight, 0);
    if (window.innerWidth <= 600) {
      this.canvasWrap.style.height = ""; // téléphone : hauteur fixée par la feuille de style
    } else if (chrome > 0) {
      const free = window.innerHeight - chrome - STAGE_MARGIN_PX;
      this.canvasWrap.style.height = `${Math.max(420, Math.min(860, free))}px`;
    }
    this.resizeCanvas();
  }

  setScope(scope) {
    if (scope !== "code" && scope !== "docs" && scope !== "bi") return;
    this.scope = scope;
    this.filterGroup = "";
    this.isolatedCluster = null;
    this.beacon = null;
    this.highlightedHits.clear();
    this.selectedIdx = -1;
    this.updateScopeControls();
    this.load(true);
  }

  setProjection(proj) {
    if (proj !== "pca" && proj !== "umap") return;
    if (this.projection === proj) return;
    const prev = this.projection;
    this.projection = proj;
    this.updateProjButtons();
    if (this.points.length > 0) {
      this.morph = {
        active: true,
        startTs: performance.now(),
        duration: 520,
        fromProj: prev,
        toProj: proj,
      };
      this.updateBadgesFromData();
      this.zoomToFit();
    } else {
      this.load(true);
    }
  }

  setDims(dims) {
    const next = dims === 3 ? 3 : 2;
    if (this.dims === next) return;
    this.dims = next;
    this.updateProjButtons();
    this.updateBadgesFromData();
    this.gpuDirty = true;
    this.zoomToFit();
  }

  updateProjButtons() {
    const byId = (id) => document.getElementById(id);
    byId("vmProjUmap")?.classList.toggle("primary", this.projection === "umap");
    byId("vmProjPca")?.classList.toggle("primary", this.projection === "pca");
    byId("vmDims2")?.classList.toggle("primary", this.dims === 2);
    byId("vmDims3")?.classList.toggle("primary", this.dims === 3);
  }

  updateScopeControls() {
    const byId = (id) => document.getElementById(id);
    byId("vmScopeCode")?.classList.toggle("primary", this.scope === "code");
    byId("vmScopeDocs")?.classList.toggle("primary", this.scope === "docs");
    byId("vmScopeBi")?.classList.toggle("primary", this.scope === "bi");

    const colorSel = byId("vmColorBy");
    if (colorSel) {
      if (this.scope === "bi") {
        colorSel.innerHTML = `
          <option value="twins">Couleur : dérive code ↔ doc</option>
          <option value="community">Couleur : par communauté</option>
          <option value="group">Couleur : par dépôt ou vault</option>`;
        this.colorBy = "twins";
      } else if (this.scope === "code") {
        colorSel.innerHTML = `
          <option value="community">Couleur : par communauté</option>
          <option value="group">Couleur : par dépôt</option>
          <option value="language">Couleur : par langage</option>
          <option value="kind">Couleur : par type</option>`;
        if (this.colorBy === "twins" || this.colorBy === "folder") this.colorBy = "community";
      } else {
        colorSel.innerHTML = `
          <option value="community">Couleur : par communauté</option>
          <option value="group">Couleur : par vault</option>
          <option value="folder">Couleur : par dossier</option>`;
        if (this.colorBy === "twins" || this.colorBy === "language") this.colorBy = "community";
      }
      colorSel.value = this.colorBy;
    }
    const strip = byId("vmSemanticHits");
    if (strip) strip.innerHTML = "";
  }

  startLoop() {
    if (this.running) return;
    this.running = true;
    this.resizeCanvas();
    const tick = (ts) => {
      if (!this.running) return;
      this.stepCamera();
      this.draw(ts || 0);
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
    if (!this.canvasWrap) return;
    const rect = this.canvasWrap.getBoundingClientRect();
    if (rect.width < 10 || rect.height < 10) return;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const w = Math.floor(rect.width);
    const h = Math.floor(rect.height);
    this.width = w;
    this.height = h;
    this.dpr = dpr;

    if (this.renderer) {
      this.renderer.resize(w, h, dpr);
    }
    if (this.overlayCanvas) {
      const pw = Math.floor(w * dpr);
      const ph = Math.floor(h * dpr);
      if (this.overlayCanvas.width !== pw || this.overlayCanvas.height !== ph) {
        this.overlayCanvas.width = pw;
        this.overlayCanvas.height = ph;
        this.overlayCanvas.style.width = `${w}px`;
        this.overlayCanvas.style.height = `${h}px`;
      }
    }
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
      this.filterGroup = "";
      this.isolatedCluster = null;
      this.beacon = null;
      this.highlightedHits.clear();
      this.selectedIdx = -1;
    }

    const seq = ++this.loadSeq;
    const badge = document.getElementById("vmStatusBadge");
    if (badge) badge.textContent = "Calcul UMAP / PCA / k-NN…";

    try {
      const params = new URLSearchParams({
        scope: this.scope,
        projection: this.projection,
        dims: "3",
        sample_limit: String(this.sampleLimit || 1500),
        k: "12",
        include_edges: "true",
        include_both: "true",
      });
      if (this.filterGroup) {
        params.set(this.scope === "code" ? "repo_id" : "vault_id", this.filterGroup);
      }
      const res = await this.api(
        `/v1/projects/${encodeURIComponent(project)}/vectors/map?${params.toString()}`
      );
      if (seq !== this.loadSeq) return;
      this.ingestData(res);
      this.startLoop();
      // Les barres viennent de changer de hauteur (compteurs, légende) : la scène d'abord, le cadrage ensuite.
      this.fitStage();
      this.zoomToFit();
    } catch (err) {
      if (badge) badge.textContent = "Erreur Qdrant / Manifold";
      this.toast(`Carte vectorielle : ${err.message}`, "err");
    }
  }

  ingestData(res) {
    this.data = res;
    this.points = (res.points || []).map((p) => {
      const primary = [p.x * WORLD_SCALE, p.y * WORLD_SCALE, (p.z || 0) * WORLD_SCALE];
      const alt = [
        (p.alt_x ?? p.x) * WORLD_SCALE,
        (p.alt_y ?? p.y) * WORLD_SCALE,
        (p.alt_z ?? p.z ?? 0) * WORLD_SCALE,
      ];
      return {
        ...p,
        posUmap: res.projection === "umap" ? primary : alt,
        posPca: res.projection === "pca" ? primary : alt,
      };
    });

    this.pointById.clear();
    this.pointIdxBySymbolId.clear();
    this.points.forEach((p, idx) => {
      this.pointById.set(p.id, idx);
      if (p.symbol_id != null) this.pointIdxBySymbolId.set(p.symbol_id, idx);
    });

    this.communityById.clear();
    for (const c of res.communities || []) {
      this.communityById.set(c.id, c);
    }
    this.knnEdges = res.knn_edges || [];
    this.biLinks = res.bi_links || [];
    this.isolatedCluster = null;
    this.selectedIdx = -1;
    this.morph.active = false;
    this.gpuDirty = true;

    const sel = document.getElementById("vmGroupFilter");
    if (sel && !this.filterGroup) {
      const label =
        this.scope === "code"
          ? "Tous les dépôts"
          : this.scope === "docs"
            ? "Tous les vaults"
            : "Tout (code + docs)";
      const groups = res.groups || [];
      sel.innerHTML =
        `<option value="">${label}</option>` +
        groups.map((g) => `<option value="${escHtml(g.id)}">${escHtml(g.id)} (${fmtNum(g.count)})</option>`).join("");
    }

    this.updateProjButtons();
    this.updateScopeControls();
    this.updateBadgesFromData();
    this.renderLegend();
    this.renderDetail(null);
  }

  updateBadgesFromData() {
    const res = this.data;
    if (!res) return;
    const ev = res.explained_variance_3d || [
      res.explained_variance?.[0] || 0,
      res.explained_variance?.[1] || 0,
      0,
    ];
    const badge = document.getElementById("vmStatusBadge");
    if (badge) {
      const modeTxt = `${this.projection.toUpperCase()} ${this.dims}D`;
      const eng = this.renderer ? this.renderer.backend.toUpperCase() : "2D";
      badge.textContent = `${plural(res.sample_count ?? 0, "point", "points")} • ${fmtNum(res.dimensions ?? 0)} dim. • ${modeTxt} • ${plural(this.knnEdges.length, "lien k-NN", "liens k-NN")} • ${eng}`;
      badge.className = res.sample_count > 0 ? "badge ok" : "badge warn";
    }
    const prov = document.getElementById("vmProvenanceBar");
    if (prov) {
      const biBadge =
        this.scope === "bi"
          ? `<span class="badge warn">${plural(res.undocumented_count ?? 0, "symbole non documenté", "symboles non documentés")} • ${plural(res.orphan_doc_count ?? 0, "note orpheline", "notes orphelines")}</span>`
          : "";
      prov.innerHTML = `
        <span class="badge accent">Espace : ${escHtml({ code: "code", docs: "vaults", bi: "bi-espace" }[res.scope] || res.scope)}</span>
        <span class="badge">Modèle : ${escHtml(res.model || "off")}</span>
        <span class="badge mono">Collection : ${escHtml(res.collection || "—")}</span>
        <span class="badge" title="Part de la variance portée par les trois premiers axes PCA">Variance PCA : ${fmtNum((ev[0] + ev[1] + ev[2]) * 100, 1)} %</span>
        ${biBadge}`;
    }
  }

  renderLegend() {
    const box = document.getElementById("vmLegend");
    if (!box) return;
    const counts = new Map();
    for (const p of this.points) {
      const k = this.pointCategoryKey(p);
      counts.set(k, (counts.get(k) || 0) + 1);
    }
    const entries = Array.from(counts.entries()).sort((a, b) => b[1] - a[1]);
    box.innerHTML = entries.length
      ? entries
          .slice(0, 18)
          .map(([k, cnt]) => {
            const col = this.categoryColor(k);
            const active = this.isolatedCluster === k;
            const dimmed = this.isolatedCluster && !active;
            return `<button class="gx-chip ${active ? "active" : ""}" style="opacity:${dimmed ? 0.42 : 1}" data-vm-cluster="${escHtml(k)}" title="Cliquer pour isoler">
              <span class="gx-swatch" style="background:${col}"></span>
              <span>${escHtml(this.categoryLabel(k))}</span>
              <span class="gx-cnt">${fmtNum(cnt)}</span>
            </button>`;
          })
          .join("")
      : '<span class="meta">Aucun cluster vectoriel disponible.</span>';
  }

  async enrichCommunitiesLlm() {
    const project = this.getProject();
    if (!project) return;
    const btn = document.getElementById("vmBtnEnrichLlm");
    if (btn) btn.disabled = true;
    const scopeMap = this.scope === "docs" ? "vec_docs" : this.scope === "bi" ? "vec_bi" : "vec_code";
    try {
      const res = await this.api(`/v1/projects/${encodeURIComponent(project)}/graph/communities/enrich`, {
        method: "POST",
        body: JSON.stringify({ scope: scopeMap }),
      });
      const byCid = new Map((res.communities || []).map((c) => [c.community_id, c]));
      for (const c of this.data?.communities || []) {
        const up = byCid.get(c.id);
        if (up) {
          c.llm_label = up.llm_label;
          c.llm_summary = up.llm_summary;
        }
      }
      this.renderLegend();
      this.toast(
        res.advisor_enabled
          ? `Territoires nommés (${res.model}) : ${plural(res.enriched_count, "communauté", "communautés")}`
          : "Conseiller off : étiquettes TF-IDF déterministes actives.",
        res.advisor_enabled ? "ok" : "info"
      );
    } catch (err) {
      this.toast(err.message, "err");
    } finally {
      if (btn) btn.disabled = false;
    }
  }

  async runLiveQueryBeacon() {
    const inp = document.getElementById("vmQueryInput");
    const strip = document.getElementById("vmSemanticHits");
    const q = inp ? inp.value.trim() : "";
    if (!q) return;
    const project = this.getProject();
    if (!project) return;
    if (strip) strip.innerHTML = '<span class="meta">Télescope Sémantique en direct (embedding + Qdrant)…</span>';

    try {
      const res = await this.api(`/v1/projects/${encodeURIComponent(project)}/vectors/beacon`, {
        method: "POST",
        body: JSON.stringify({
          query: q,
          scope: this.scope,
          projection: this.projection,
          dims: this.dims,
          limit: 12,
          sample_limit: this.sampleLimit,
        }),
      });

      this.beacon = res;
      this.highlightedHits.clear();
      const hitEntries = [];
      (res.code_hits || []).forEach((h, idx) => {
        const pIdx =
          (h.point_id ? this.pointById.get(h.point_id) : null) ??
          (h.symbol_id != null ? this.pointIdxBySymbolId.get(h.symbol_id) : null);
        if (pIdx != null && !this.highlightedHits.has(pIdx)) {
          this.highlightedHits.set(pIdx, { rank: idx + 1, score: h.score, kind: "code" });
        }
        hitEntries.push({ hit: h, pIdx });
      });
      (res.doc_hits || []).forEach((h, idx) => {
        const pIdx = h.point_id ? this.pointById.get(h.point_id) : null;
        if (pIdx != null && !this.highlightedHits.has(pIdx)) {
          this.highlightedHits.set(pIdx, { rank: idx + 1, score: h.score, kind: "doc" });
        }
        hitEntries.push({ hit: h, pIdx });
      });

      this.gpuDirty = true;

      if (strip) {
        const srcBadge =
          res.source === "qdrant_live"
            ? `<span class="badge ok">Phare live • cohérence ${fmtNum(res.coherence * 100)} %</span>`
            : '<span class="badge warn">Repli SQLite</span>';
        const codeChips = (res.code_hits || [])
          .slice(0, 5)
          .map((h) => {
            const pIdx =
              (h.point_id ? this.pointById.get(h.point_id) : null) ??
              (h.symbol_id != null ? this.pointIdxBySymbolId.get(h.symbol_id) : null);
            const attr =
              pIdx != null
                ? `data-vm-focus-idx="${pIdx}"`
                : `data-vm-jump-graph="${escHtml(h.label)}" data-vm-jump-repo="${escHtml(h.group)}"`;
            return `<button class="sm" ${attr}>Code : ${escHtml(clip(h.label.split("::").pop(), 26))} (${fmtScore(h.score)})</button>`;
          })
          .join("");
        const docChips = (res.doc_hits || [])
          .slice(0, 4)
          .map((h) => {
            const pIdx = h.point_id ? this.pointById.get(h.point_id) : null;
            const attr =
              pIdx != null
                ? `data-vm-focus-idx="${pIdx}"`
                : `data-vm-read-note="${escHtml(h.file_path)}" data-vm-vault-id="${escHtml(h.vault_id || "")}"`;
            return `<button class="sm" ${attr}>Doc : ${escHtml(clip(h.label, 26))} (${fmtScore(h.score)})</button>`;
          })
          .join("");
        strip.innerHTML = srcBadge + codeChips + docChips;
      }

      // Recentre la caméra sur le phare projeté
      const bPos = this.beaconWorldPos(performance.now());
      if (this.dims === 2) {
        this.cam2d.tx = bPos[0];
        this.cam2d.ty = bPos[1];
        this.cam2d.tzoom = Math.max(this.cam2d.zoom, 1.55);
        this.cam2d.flying = true;
      } else {
        this.cam3d.tcx = bPos[0];
        this.cam3d.tcy = bPos[1];
        this.cam3d.tcz = bPos[2];
        this.cam3d.tdist = Math.min(this.cam3d.dist, 420);
        this.cam3d.flying = true;
      }
    } catch (err) {
      if (strip) strip.innerHTML = `<span class="badge danger">${escHtml(err.message)}</span>`;
      this.toast(err.message, "err");
    }
  }

  /** Téléportation depuis le Graphe AST vers la Carte Vectorielle en conservant la sélection. */
  async teleportFromGraphSymbol(node) {
    if (!node) return;
    if (this.scope === "docs") this.setScope("code");
    await this.load(false);

    const idxById = this.pointIdxBySymbolId.get(node.id);
    if (idxById != null) {
      this.focusPointIdx(idxById);
      return;
    }
    const idxByName = this.points.findIndex(
      (p) => p.label === node.qualified_name || p.label === node.name
    );
    if (idxByName >= 0) {
      this.focusPointIdx(idxByName);
      return;
    }
    // Si absent de l'échantillon actuel : projette via Live Query Beacon !
    const inp = document.getElementById("vmQueryInput");
    if (inp) inp.value = node.qualified_name || node.name;
    await this.runLiveQueryBeacon();
  }

  currentPointWorldPos(p, ts) {
    if (!this.morph.active) {
      const src = this.projection === "umap" ? p.posUmap : p.posPca;
      return [src[0], src[1], this.dims === 3 ? src[2] : 0];
    }
    const rawT = Math.min(1, Math.max(0, (ts - this.morph.startTs) / this.morph.duration));
    const t = easeInOutCubic(rawT);
    const a = this.morph.fromProj === "umap" ? p.posUmap : p.posPca;
    const b = this.morph.toProj === "umap" ? p.posUmap : p.posPca;
    return [
      a[0] + (b[0] - a[0]) * t,
      a[1] + (b[1] - a[1]) * t,
      this.dims === 3 ? a[2] + (b[2] - a[2]) * t : 0,
    ];
  }

  beaconWorldPos(ts) {
    if (!this.beacon) return [0, 0, 0];
    const p = (this.beacon.pca_pos || [0, 0, 0]).map((v) => v * WORLD_SCALE);
    const u = (this.beacon.umap_pos || [0, 0, 0]).map((v) => v * WORLD_SCALE);
    if (!this.morph.active) {
      const src = this.projection === "umap" ? u : p;
      return [src[0], src[1], this.dims === 3 ? src[2] : 0];
    }
    const rawT = Math.min(1, Math.max(0, (ts - this.morph.startTs) / this.morph.duration));
    const t = easeInOutCubic(rawT);
    const a = this.morph.fromProj === "umap" ? u : p;
    const b = this.morph.toProj === "umap" ? u : p;
    return [
      a[0] + (b[0] - a[0]) * t,
      a[1] + (b[1] - a[1]) * t,
      this.dims === 3 ? a[2] + (b[2] - a[2]) * t : 0,
    ];
  }

  /** Cadre le nuage réellement affiché, sans passer sous la légende posée dans la scène. */
  zoomToFit() {
    const w = this.width || 800;
    const h = this.height || 460;
    const source = (p) => (this.projection === "umap" ? p.posUmap : p.posPca);
    // Légende : colonne à droite (bureau) ou bandeau en bas (téléphone). On lit la disposition
    // réelle : une colonne de quatre entrées est plus large que haute.
    const legend = document.getElementById("vmLegend");
    const legW = legend?.offsetWidth || 0;
    const legH = legend?.offsetHeight || 0;
    const column = legW > 0 && getComputedStyle(legend).flexDirection === "column";
    const padRight = column ? Math.min(w * 0.35, legW + 12) : 0;
    const padBottom = column ? 0 : Math.min(h * 0.3, legH);

    if (this.dims === 3) {
      // 3D : silhouette vue sous l'angle courant, ajustée au rectangle resté libre.
      const flat = new Float32Array(this.points.length * 3);
      this.points.forEach((p, i) => {
        const src = source(p);
        flat[i * 3] = src[0];
        flat[i * 3 + 1] = src[1];
        flat[i * 3 + 2] = src[2] || 0;
      });
      const fit = fitOrbitCamera(flat, this.cam3d.yaw, this.cam3d.pitch, Math.min(w, h) * 0.95, {
        cx: -padRight * 0.5,
        cy: -padBottom * 0.5,
        halfW: (w - padRight) * 0.5 - 48,
        halfH: (h - padBottom) * 0.5 - 40,
      }) || { cx: 0, cy: 0, cz: 0, dist: 760 };
      this.cam3d.tcx = fit.cx;
      this.cam3d.tcy = fit.cy;
      this.cam3d.tcz = fit.cz;
      this.cam3d.tdist = Math.max(80, Math.min(3600, fit.dist));
      this.cam3d.flying = true;
      return;
    }

    let minX = -WORLD_SCALE, maxX = WORLD_SCALE, minY = -WORLD_SCALE, maxY = WORLD_SCALE;
    if (this.points.length) {
      minX = minY = Infinity;
      maxX = maxY = -Infinity;
      for (const p of this.points) {
        const src = source(p);
        if (src[0] < minX) minX = src[0];
        if (src[0] > maxX) maxX = src[0];
        if (src[1] < minY) minY = src[1];
        if (src[1] > maxY) maxY = src[1];
      }
    }
    // Marges : les étiquettes de territoires dépassent du nuage.
    const zoom = Math.min(
      (w - padRight - 150) / Math.max(1, maxX - minX),
      (h - padBottom - 96) / Math.max(1, maxY - minY)
    );
    this.cam2d.tzoom = Math.max(0.08, Math.min(4, zoom));
    this.cam2d.tx = (minX + maxX) * 0.5 + padRight / (2 * this.cam2d.tzoom);
    this.cam2d.ty = (minY + maxY) * 0.5 + padBottom / (2 * this.cam2d.tzoom);
    this.cam2d.flying = true;
  }

  focusPointIdx(idx) {
    const p = this.points[idx];
    if (!p) return;
    this.selectedIdx = idx;
    this.gpuDirty = true;
    const wp = this.currentPointWorldPos(p, performance.now());
    if (this.dims === 2) {
      this.cam2d.tx = wp[0];
      this.cam2d.ty = wp[1];
      this.cam2d.tzoom = Math.max(this.cam2d.zoom, 1.8);
      this.cam2d.flying = true;
    } else {
      this.cam3d.tcx = wp[0];
      this.cam3d.tcy = wp[1];
      this.cam3d.tcz = wp[2];
      this.cam3d.tdist = Math.min(this.cam3d.dist, 360);
      this.cam3d.flying = true;
    }
    this.renderDetail(p, idx);
  }

  renderDetail(p, idx = -1) {
    const box = document.getElementById("vmDetailBox");
    if (!box) return;
    if (!p) {
      box.innerHTML =
        '<div class="empty">Cliquez sur un point du nuage UMAP/PCA pour inspecter ses voisins cosinus ou téléporter vers le Graphe AST.</div>';
      return;
    }
    const hit = idx >= 0 ? this.highlightedHits.get(idx) : null;
    const col = this.categoryColor(this.pointCategoryKey(p));
    const comm = this.communityById.get(p.community_id);
    const commLabel = comm ? comm.llm_label || comm.auto_label : `Territoire #${p.community_id ?? 0}`;

    // Voisins k-NN directs dans l'espace 4096d
    const knnChips = [];
    if (idx >= 0 && this.knnEdges.length > 0) {
      for (const e of this.knnEdges) {
        if (e.source_idx === idx && this.points[e.target_idx]) {
          knnChips.push({ idx: e.target_idx, w: e.weight, p: this.points[e.target_idx] });
        } else if (e.target_idx === idx && this.points[e.source_idx]) {
          knnChips.push({ idx: e.source_idx, w: e.weight, p: this.points[e.source_idx] });
        }
        if (knnChips.length >= 6) break;
      }
    }

    const actionBtn = !p.is_doc
      ? `<button class="sm primary" data-vm-jump-graph="${escHtml(p.label)}" data-vm-jump-repo="${escHtml(p.repo_id || "")}">↗ Téléporter dans le Graphe AST</button>`
      : `<button class="sm primary" data-vm-read-note="${escHtml(p.file_path)}" data-vm-vault-id="${escHtml(p.vault_id || "")}">Lire la note</button>`;

    box.innerHTML = `
      <div class="item-card selected">
        <div class="between">
          <div class="row">
            <span class="gx-swatch" style="background:${col}"></span>
            <strong class="mono">${escHtml(p.label)}</strong>
            ${hit ? `<span class="badge ok">Phare #${hit.rank} (${fmtScore(hit.score)})</span>` : ""}
            <span class="badge">${escHtml(commLabel)}</span>
          </div>
          ${actionBtn}
        </div>
        <div class="meta mono" style="margin-top:4px">
          <span>${escHtml(p.group)}</span>
          ${p.kind ? `<span>${escHtml(p.kind)}</span>` : ""}
          ${p.language ? `<span>${escHtml(p.language)}</span>` : ""}
          <span>${escHtml(p.file_path)}${p.start_line != null ? `:${p.start_line}` : ""}</span>
          <span>${this.projection.toUpperCase()} (${p.x.toFixed(3)}, ${p.y.toFixed(3)}${this.dims === 3 ? `, ${(p.z || 0).toFixed(3)}` : ""})</span>
        </div>
        ${
          knnChips.length
            ? `<div class="row" style="margin-top:6px"><span class="meta">Voisins cosinus 4096d :</span>${knnChips
                .map(
                  (nb) =>
                    `<button class="sm" data-vm-focus-idx="${nb.idx}">${escHtml(clip(nb.p.label.split("::").pop(), 24))} (${fmtScore(nb.w)})</button>`
                )
                .join("")}</div>`
            : ""
        }
      </div>`;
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

  rebuildGpuBuffers(ts) {
    if (!this.renderer) return;
    const n = this.points.length;
    this.posArr = new Float32Array(n * 3);
    const colArr = new Float32Array(n * 4);
    const radArr = new Float32Array(n);
    const ringArr = new Float32Array(n);

    for (let i = 0; i < n; i++) {
      const p = this.points[i];
      const wp = this.currentPointWorldPos(p, ts);
      this.posArr[i * 3] = wp[0];
      this.posArr[i * 3 + 1] = wp[1];
      this.posArr[i * 3 + 2] = wp[2];

      const cat = this.pointCategoryKey(p);
      const isHit = this.highlightedHits.has(i);
      const isSel = i === this.selectedIdx;
      const isHov = i === this.hoveredIdx;
      const isIso = !this.isolatedCluster || this.isolatedCluster === cat;

      const alpha = isHit || isSel || isHov ? 1.0 : isIso ? 0.85 : 0.10;
      const rgba = parseColorToRgba(this.categoryColor(cat), alpha);
      colArr[i * 4] = rgba[0];
      colArr[i * 4 + 1] = rgba[1];
      colArr[i * 4 + 2] = rgba[2];
      colArr[i * 4 + 3] = rgba[3];

      radArr[i] = isSel || isHov ? 6.8 : isHit ? 6.0 : p.is_doc ? 4.4 : 3.5;
      ringArr[i] = isHit ? 2.0 : isSel || isHov ? 1.0 : 0.0;
    }

    this.renderer.setNodes(n, this.posArr, colArr, radArr, ringArr);
    this.rebuildEdgeGpuBuffer();
    this.gpuDirty = false;
  }

  rebuildEdgeGpuBuffer() {
    if (!this.renderer) return;
    const light = isLightTheme();
    const knnCol = parseColorToRgba(light ? "#475569" : "#64748b", 0.16);
    const biCol = parseColorToRgba("#f59e0b", 0.58);

    const pos = [];
    const col = [];
    const pushSeg = (ia, ib, rgba) => {
      pos.push(
        this.posArr[ia * 3], this.posArr[ia * 3 + 1], this.posArr[ia * 3 + 2],
        this.posArr[ib * 3], this.posArr[ib * 3 + 1], this.posArr[ib * 3 + 2]
      );
      col.push(rgba[0], rgba[1], rgba[2], rgba[3], rgba[0], rgba[1], rgba[2], rgba[3]);
    };

    if (this.showKnnEdges) {
      const maxKnn = Math.min(this.knnEdges.length, 32000);
      for (let i = 0; i < maxKnn; i++) {
        const e = this.knnEdges[i];
        if (e.source_idx < this.points.length && e.target_idx < this.points.length) {
          pushSeg(e.source_idx, e.target_idx, knnCol);
        }
      }
    }

    if (this.scope === "bi") {
      for (const e of this.biLinks) {
        if (e.source_idx < this.points.length && e.target_idx < this.points.length) {
          pushSeg(e.source_idx, e.target_idx, biCol);
        }
      }
    }

    this.renderer.setEdges(pos.length / 3, new Float32Array(pos), new Float32Array(col));
  }

  draw(ts) {
    if (!this.renderer || !this.width || !this.height) return;
    const light = isLightTheme();
    if (this._lastLight !== light) {
      this._lastLight = light;
      this.gpuDirty = true;
    }
    if (this.morph.active) {
      const done = ts - this.morph.startTs >= this.morph.duration;
      const n = this.points.length;
      if (this.posArr.length !== n * 3) {
        this.rebuildGpuBuffers(ts);
      } else {
        for (let i = 0; i < n; i++) {
          const wp = this.currentPointWorldPos(this.points[i], ts);
          this.posArr[i * 3] = wp[0];
          this.posArr[i * 3 + 1] = wp[1];
          this.posArr[i * 3 + 2] = wp[2];
        }
        this.renderer.updatePositions(this.posArr);
        if (this.showKnnEdges || this.scope === "bi") this.rebuildEdgeGpuBuffer();
      }
      if (done) this.morph.active = false;
    } else if (this.gpuDirty) {
      this.rebuildGpuBuffers(ts);
    }

    const is3d = this.dims === 3;
    const baseEdgeAlphaScale =
      this.points.length > 8000 ? 0.55 : this.isolatedCluster ? 0.25 : 1.0;
    this.renderer.render({
      is3d,
      cam2d: this.cam2d,
      cam3d: this.cam3d,
      nodeScale: 1.0,
      baseEdgeAlphaScale,
      bgRgb: light ? [0.961, 0.961, 0.969] : [0.039, 0.039, 0.051],
      bgHex: light ? "#f5f5f7" : "#0a0a0d",
    });
    this.drawOverlay(ts, light, is3d);
    this.updateFps(ts, is3d);
  }

  updateFps(ts, is3d) {
    this.fpsStats.frames += 1;
    if (ts - this.fpsStats.lastTs >= 600) {
      const elapsed = Math.max(1, ts - this.fpsStats.lastTs);
      this.fpsStats.fps = Math.round((this.fpsStats.frames * 1000) / elapsed);
      this.fpsStats.frames = 0;
      this.fpsStats.lastTs = ts;
      const lod = computeLodLevel("auto", this.cam2d.zoom, is3d, this.cam3d.dist);
      const badge = document.getElementById("vmPerfBadge");
      if (badge) {
        const eng = this.renderer?.backend?.toUpperCase() || "2D";
        badge.textContent = `${eng} • ${this.fpsStats.fps} fps • LOD ${lod.toUpperCase()}`;
      }
    }
  }

  worldToScreen(wx, wy, wz) {
    if (this.dims === 2) {
      return {
        sx: (wx - this.cam2d.x) * this.cam2d.zoom + this.width * 0.5,
        sy: (wy - this.cam2d.y) * this.cam2d.zoom + this.height * 0.5,
      };
    }
    const dx = wx - this.cam3d.cx, dy = wy - this.cam3d.cy, dz = wz - this.cam3d.cz;
    const cy = Math.cos(this.cam3d.yaw), sy = Math.sin(this.cam3d.yaw);
    const cp = Math.cos(this.cam3d.pitch), sp = Math.sin(this.cam3d.pitch);
    const x1 = dx * cy - dz * sy;
    const z1 = dx * sy + dz * cy;
    const y2 = dy * cp - z1 * sp;
    const z2 = dy * sp + z1 * cp;
    const zCam = z2 + this.cam3d.dist;
    if (zCam < 20) return null;
    const fov = Math.min(this.width || 800, this.height || 460) * 0.95;
    const sc = fov / zCam;
    return { sx: this.width * 0.5 + x1 * sc, sy: this.height * 0.5 + y2 * sc };
  }

  drawOverlay(ts, light, is3d) {
    if (!this.overlayCtx) return;
    const ctx = this.overlayCtx;
    ctx.save();
    ctx.scale(this.dpr, this.dpr);
    ctx.clearRect(0, 0, this.width, this.height);

    const fg = light ? "#1d1d1f" : "#f5f5f7";
    const muted = light ? "#6e6e73" : "#98989f";
    const lod = computeLodLevel("auto", this.cam2d.zoom, is3d, this.cam3d.dist);

    // 1. Axes orthogonaux en PCA 2D
    if (!is3d && this.projection === "pca") {
      const o = this.worldToScreen(0, 0, 0);
      if (o) {
        ctx.strokeStyle = light ? "rgba(15,23,42,0.12)" : "rgba(148,163,184,0.14)";
        ctx.setLineDash([4, 4]);
        ctx.beginPath();
        ctx.moveTo(0, o.sy);
        ctx.lineTo(this.width, o.sy);
        ctx.moveTo(o.sx, 0);
        ctx.lineTo(o.sx, this.height);
        ctx.stroke();
        ctx.setLineDash([]);
      }
    }

    // 2. Contours KDE & Enveloppes convexes douces par communauté (2D)
    const commScreen = new Map();
    const commCenter = new Map();
    const allScreenPts = [];
    for (let i = 0; i < this.points.length; i++) {
      const p = this.points[i];
      const wx = this.posArr[i * 3] ?? 0;
      const wy = this.posArr[i * 3 + 1] ?? 0;
      const wz = this.posArr[i * 3 + 2] ?? 0;
      const sp = this.worldToScreen(wx, wy, wz);
      if (!sp) continue;

      let cc = commCenter.get(p.community_id);
      if (!cc) {
        cc = { sx: 0, sy: 0, count: 0 };
        commCenter.set(p.community_id, cc);
      }
      cc.sx += sp.sx;
      cc.sy += sp.sy;
      cc.count += 1;

      if (!is3d && this.showContours && sp.sx > -40 && sp.sx < this.width + 40 && sp.sy > -40 && sp.sy < this.height + 40) {
        allScreenPts.push([sp.sx, sp.sy]);
        let arr = commScreen.get(p.community_id);
        if (!arr) {
          arr = [];
          commScreen.set(p.community_id, arr);
        }
        if (arr.length < 300) arr.push([sp.sx, sp.sy]);
      }
    }

    if (!is3d && this.showContours && allScreenPts.length >= 12) {
      const contours = computeDensityContours(allScreenPts, this.width, this.height, [0.30, 0.62]);
      ctx.save();
      for (const c of contours) {
        ctx.strokeStyle = light
          ? `rgba(14, 165, 233, ${c.ratio > 0.5 ? 0.28 : 0.15})`
          : `rgba(56, 189, 248, ${c.ratio > 0.5 ? 0.28 : 0.14})`;
        ctx.lineWidth = c.ratio > 0.5 ? 1.4 : 1.0;
        ctx.beginPath();
        for (const [x1, y1, x2, y2] of c.segments) {
          ctx.moveTo(x1, y1);
          ctx.lineTo(x2, y2);
        }
        ctx.stroke();
      }
      for (const [cid, pts] of commScreen.entries()) {
        if (pts.length < 4) continue;
        const hull = computeSmoothHull(pts, 14);
        if (hull.length < 3) continue;
        const col = deterministicColor(`vcomm:${cid}`, light);
        ctx.fillStyle = col;
        ctx.globalAlpha = 0.05;
        ctx.beginPath();
        ctx.moveTo(hull[0][0], hull[0][1]);
        for (let k = 1; k < hull.length; k++) ctx.lineTo(hull[k][0], hull[k][1]);
        ctx.closePath();
        ctx.fill();
      }
      ctx.restore();
    }

    const grid = new LabelCollisionGrid(this.width, this.height, 92, 20);

    // 3. Télescope sémantique (phare lumineux, halo de trois anneaux, rayons vers les voisins)
    if (this.beacon) {
      const bp = this.beaconWorldPos(ts);
      const bScr = this.worldToScreen(bp[0], bp[1], bp[2]);
      if (bScr) {
        const pulse = 0.5 + 0.5 * Math.sin(ts * 0.006);
        ctx.save();

        // L'étiquette du phare réserve sa place en premier : rangs et territoires l'évitent.
        ctx.font = "700 11px Inter, system-ui, sans-serif";
        const beaconLabel = `✦ ${clip(this.beacon.query, 48)}`;
        const beaconLabelWidth = ctx.measureText(beaconLabel).width;
        grid.forcePlace(bScr.sx + 12, bScr.sy - 12, beaconLabelWidth + 16, 20, 4);

        // Rayons vers les hits présents sur la carte
        ctx.strokeStyle = "rgba(34, 197, 94, 0.35)";
        ctx.lineWidth = 1.2;
        ctx.font = "700 10px ui-monospace, monospace";
        for (const [pIdx, hMeta] of this.highlightedHits.entries()) {
          const hs = this.worldToScreen(
            this.posArr[pIdx * 3],
            this.posArr[pIdx * 3 + 1],
            this.posArr[pIdx * 3 + 2]
          );
          if (!hs) continue;
          ctx.beginPath();
          ctx.moveTo(bScr.sx, bScr.sy);
          ctx.lineTo(hs.sx, hs.sy);
          ctx.stroke();
          const rank = `#${hMeta.rank}`;
          if (grid.tryPlace(hs.sx + 8, hs.sy - 5, ctx.measureText(rank).width, 12, 2)) {
            ctx.fillStyle = fg;
            ctx.fillText(rank, hs.sx + 8, hs.sy - 5);
          }
        }

        // Halo de trois anneaux : un repère visuel, sans valeur (une distance projetée n'est pas une similarité).
        const baseRing = (this.dims === 2 ? this.cam2d.zoom : 1.0) * 52;
        const radii = [baseRing * 0.65, baseRing * 1.25, baseRing * 2.0];
        radii.forEach((r, idx) => {
          ctx.strokeStyle = idx === 0 ? "#22c55e" : "#38bdf8";
          ctx.globalAlpha = 0.55 - idx * 0.14;
          ctx.lineWidth = 1.3;
          ctx.setLineDash([4, 4]);
          ctx.beginPath();
          ctx.arc(bScr.sx, bScr.sy, r, 0, Math.PI * 2);
          ctx.stroke();
        });
        ctx.setLineDash([]);

        // Phare central pulsant
        const haloR = 18 + pulse * 10;
        const grad = ctx.createRadialGradient(bScr.sx, bScr.sy, 2, bScr.sx, bScr.sy, haloR);
        grad.addColorStop(0, "rgba(255,255,255,0.95)");
        grad.addColorStop(0.4, "rgba(34,197,94,0.65)");
        grad.addColorStop(1, "rgba(56,189,248,0)");
        ctx.globalAlpha = 1.0;
        ctx.fillStyle = grad;
        ctx.beginPath();
        ctx.arc(bScr.sx, bScr.sy, haloR, 0, Math.PI * 2);
        ctx.fill();

        // Étiquette sur une pastille : lisible même posée sur des points.
        ctx.font = "700 11px Inter, system-ui, sans-serif";
        ctx.fillStyle = light ? "rgba(255,255,255,0.92)" : "rgba(15,23,38,0.9)";
        ctx.strokeStyle = "#22c55e";
        ctx.lineWidth = 1.1;
        ctx.beginPath();
        ctx.roundRect(bScr.sx + 12, bScr.sy - 26, beaconLabelWidth + 16, 20, 8);
        ctx.fill();
        ctx.stroke();
        ctx.fillStyle = fg;
        ctx.fillText(beaconLabel, bScr.sx + 20, bScr.sy - 12);
        ctx.restore();
      }
    }

    // 4. Étiquettes de territoires & labels LOD sans collision
    if (lod !== "micro" || this.points.length > 600) {
      ctx.font = "600 11px Inter, system-ui, sans-serif";
      const sortedComms = Array.from(commCenter.entries()).sort((a, b) => b[1].count - a[1].count);
      for (const [cid, cc] of sortedComms.slice(0, 16)) {
        const cx = cc.sx / cc.count;
        const cy = cc.sy / cc.count;
        if (cx < 20 || cx > this.width - 20 || cy < 20 || cy > this.height - 20) continue;
        const meta = this.communityById.get(cid);
        const lbl = meta ? meta.llm_label || meta.auto_label : `Territoire #${cid}`;
        const txt = `${lbl} (${cc.count})`;
        const tw = ctx.measureText(txt).width + 14;
        // La pastille reste entière dans la scène quand son territoire touche un bord.
        const lx = Math.min(Math.max(cx, tw * 0.5 + 6), this.width - tw * 0.5 - 6);
        if (!grid.tryPlace(lx - tw * 0.5, cy, tw, 20)) continue;
        ctx.save();
        ctx.fillStyle = light ? "rgba(255,255,255,0.88)" : "rgba(15,23,38,0.86)";
        ctx.strokeStyle = deterministicColor(`vcomm:${cid}`, light);
        ctx.lineWidth = 1.1;
        ctx.beginPath();
        ctx.roundRect(lx - tw * 0.5, cy - 10, tw, 18, 8);
        ctx.fill();
        ctx.stroke();
        ctx.fillStyle = fg;
        ctx.textAlign = "center";
        ctx.fillText(txt, lx, cy + 3);
        ctx.restore();
      }
    }

    if (lod === "micro" || this.selectedIdx >= 0) {
      ctx.font = "11px ui-monospace, SFMono-Regular, monospace";
      const focusIdx = this.hoveredIdx >= 0 ? this.hoveredIdx : this.selectedIdx;
      if (focusIdx >= 0 && this.points[focusIdx]) {
        const sp = this.worldToScreen(
          this.posArr[focusIdx * 3],
          this.posArr[focusIdx * 3 + 1],
          this.posArr[focusIdx * 3 + 2]
        );
        if (sp) {
          ctx.fillStyle = fg;
          ctx.fillText(clip(this.points[focusIdx].label, 34), sp.sx + 10, sp.sy + 3);
        }
      }
    }

    if (this.points.length === 0) {
      ctx.fillStyle = muted;
      ctx.font = "13px Inter, system-ui, sans-serif";
      ctx.textAlign = "center";
      ctx.fillText(
        this.scope === "docs"
          ? "Aucun vecteur vault dans Qdrant (cliquez « Indexer vaults » dans Mémoire & Vaults)."
          : "Aucun vecteur dans Qdrant (configurez code_embeddings et ré-indexez un dépôt).",
        this.width * 0.5,
        this.height * 0.5
      );
    }

    ctx.restore();
  }

  canvasCoords(e) {
    const rect = this.canvasWrap.getBoundingClientRect();
    return { x: e.clientX - rect.left, y: e.clientY - rect.top };
  }

  hitTest(mx, my) {
    if (!this.renderer) return -1;
    return this.renderer.hitTest(mx, my, {
      is3d: this.dims === 3,
      cam2d: this.cam2d,
      cam3d: this.cam3d,
      nodeScale: 1.0,
    });
  }

  onPointerDown(e) {
    const pos = this.canvasCoords(e);
    if (e.pointerType === "touch" && this.pinch.down(e.pointerId, pos)) {
      // Deuxième doigt : le glisser en cours laisse la place au pincement.
      this.pointerDown = false;
      this.cam2d.flying = false;
      this.cam3d.flying = false;
      return;
    }
    this.pointerDown = true;
    this.movedSinceDown = false;
    this.lastPtr = pos;
    this.downPtr = pos;
    this.cam2d.flying = false;
    this.cam3d.flying = false;
    this.pointerMode =
      this.dims === 3 ? (e.button === 2 || e.shiftKey ? "pan3d" : "orbit") : "pan2d";
    this.canvasWrap.style.cursor = "grabbing";
  }

  onPointerMove(e) {
    if (!this.canvasWrap) return;
    const rect = this.canvasWrap.getBoundingClientRect();
    const inside =
      e.clientX >= rect.left &&
      e.clientX <= rect.right &&
      e.clientY >= rect.top &&
      e.clientY <= rect.bottom;
    const pos = { x: e.clientX - rect.left, y: e.clientY - rect.top };

    if (e.pointerType === "touch") {
      const gesture = this.pinch.move(e.pointerId, pos);
      if (gesture) {
        // Le milieu des doigts entraîne la vue, leur écartement zoome autour de ce milieu.
        this.panBy(gesture.dx, gesture.dy);
        this.zoomAt(gesture, gesture.scale);
        return;
      }
      // Pas de survol au doigt : seul un glisser en cours est suivi.
      if (this.pinch.active || !this.pointerDown) return;
    }

    if (!this.pointerDown) {
      if (!inside) {
        if (this.hoveredIdx >= 0) {
          this.hoveredIdx = -1;
          this.gpuDirty = true;
        }
        this.hideTooltip();
        return;
      }
      const idx = this.hitTest(pos.x, pos.y);
      if (idx !== this.hoveredIdx) {
        this.hoveredIdx = idx;
        this.gpuDirty = true;
      }
      this.canvasWrap.style.cursor = idx >= 0 ? "pointer" : "grab";
      if (idx >= 0) this.showTooltip(this.points[idx], idx, pos.x, pos.y);
      else this.hideTooltip();
      return;
    }

    const dx = pos.x - this.lastPtr.x;
    const dy = pos.y - this.lastPtr.y;
    // Un doigt tremble plus qu'une souris : le seuil qui distingue un toucher d'un glisser s'élargit.
    const slop = e.pointerType === "touch" ? 10 : 3;
    if (Math.hypot(pos.x - this.downPtr.x, pos.y - this.downPtr.y) > slop) {
      this.movedSinceDown = true;
    }
    this.lastPtr = pos;

    if (this.pointerMode === "pan2d" || this.pointerMode === "pan3d") {
      this.panBy(dx, dy);
    } else if (this.pointerMode === "orbit") {
      this.cam3d.yaw += dx * 0.0075;
      this.cam3d.pitch = Math.max(-1.45, Math.min(1.45, this.cam3d.pitch + dy * 0.0075));
    }
  }

  /** Déplace la vue de (dx, dy) pixels d'écran, en 2D comme en 3D. */
  panBy(dx, dy) {
    if (this.dims === 2) {
      this.cam2d.x -= dx / this.cam2d.zoom;
      this.cam2d.y -= dy / this.cam2d.zoom;
      return;
    }
    const k = this.cam3d.dist * 0.0014;
    const cy = Math.cos(this.cam3d.yaw);
    const sy = Math.sin(this.cam3d.yaw);
    this.cam3d.cx -= dx * k * cy;
    this.cam3d.cz += dx * k * sy;
    this.cam3d.cy -= dy * k;
  }

  onPointerUp(e) {
    if (e.pointerType === "touch") this.pinch.up(e.pointerId);
    if (!this.pointerDown) return;
    if (!this.movedSinceDown) {
      const idx = this.hitTest(this.lastPtr.x, this.lastPtr.y);
      if (idx >= 0 && this.points[idx]) {
        this.selectedIdx = idx;
        this.gpuDirty = true;
        this.renderDetail(this.points[idx], idx);
      }
    }
    this.pointerDown = false;
    if (this.canvasWrap) this.canvasWrap.style.cursor = "grab";
  }

  onWheel(e) {
    e.preventDefault();
    this.zoomAt(this.canvasCoords(e), e.deltaY < 0 ? 1.14 : 0.875);
  }

  /** Zoom d'un facteur donné autour d'un point de la scène (molette, ou pincement à deux doigts). */
  zoomAt(pos, factor) {
    if (this.dims === 2) {
      const wxBefore = (pos.x - this.width * 0.5) / this.cam2d.zoom + this.cam2d.x;
      const wyBefore = (pos.y - this.height * 0.5) / this.cam2d.zoom + this.cam2d.y;
      this.cam2d.zoom = Math.max(0.08, Math.min(16.0, this.cam2d.zoom * factor));
      const wxAfter = (pos.x - this.width * 0.5) / this.cam2d.zoom + this.cam2d.x;
      const wyAfter = (pos.y - this.height * 0.5) / this.cam2d.zoom + this.cam2d.y;
      this.cam2d.x += wxBefore - wxAfter;
      this.cam2d.y += wyBefore - wyAfter;
      this.cam2d.flying = false;
    } else {
      this.cam3d.dist = Math.max(80, Math.min(3600, this.cam3d.dist / factor));
      this.cam3d.flying = false;
    }
  }

  showTooltip(p, idx, x, y) {
    if (!this.tooltip) return;
    const hit = this.highlightedHits.get(idx);
    const comm = this.communityById.get(p.community_id);
    const commLbl = comm ? comm.llm_label || comm.auto_label : `Territoire #${p.community_id ?? 0}`;
    this.tooltip.style.display = "block";
    const maxL = Math.max(8, (this.width || 600) - 298);
    const maxT = Math.max(8, (this.height || 400) - 96);
    this.tooltip.style.left = `${Math.max(8, Math.min(maxL, x + 14))}px`;
    this.tooltip.style.top = `${Math.max(8, Math.min(maxT, y - 10))}px`;
    this.tooltip.innerHTML = `
      <div class="mono"><strong>${escHtml(p.label)}</strong></div>
      <div class="meta">${escHtml(p.group)}${p.kind ? ` • ${escHtml(p.kind)}` : ""}${p.language ? ` • ${escHtml(p.language)}` : ""}${hit ? ` • Phare #${hit.rank} (${fmtScore(hit.score)})` : ""}</div>
      <div class="meta">${escHtml(commLbl)}</div>
      <div class="meta mono">${escHtml(p.file_path)}${p.start_line != null ? `:${p.start_line}` : ""}</div>`;
  }

  hideTooltip() {
    if (this.tooltip) this.tooltip.style.display = "none";
  }
}

if (typeof window !== "undefined") {
  window.TrimtabVectorMap = VectorMapExplorer;
}
