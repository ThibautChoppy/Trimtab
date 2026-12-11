# Changelog — Trimtab

Toutes les évolutions notables du moteur **Trimtab** sont consignées ici.

## [1.8.1] — 2026-12-11

### Ajouté
- **Édition de licence et feature flags** (`src/licensing/`, migration `0005_licensing_reports.sql`) :
  - Éditions `personal` (défaut, gratuite) et `commercial` via `TRIMTAB_EDITION` ; licence déclarée (`TRIMTAB_LICENSEE`, `TRIMTAB_LICENSE_ID`, `TRIMTAB_LICENSE_EXPIRES_AT`, `TRIMTAB_LICENSE_ENTITLEMENTS`) derrière un trait `LicenseProvider` prêt pour une licence signée.
  - Catalogue statique de flags (`self_report.bugs`, `self_report.security`, `module.exec`, `module.design`, `module.forge`, `module.radar`) évalué selon l'édition, les droits de licence et les surcharges du groupe administrateur (`feature_flag_overrides`). Les outils MCP `design_*` et `exec_*` respectent déjà leur flag de module.
  - Groupe administrateur `TRIMTAB_ADMIN_GROUP` (défaut `administrateur`) lu dans `TRIMTAB_OIDC_GROUPS_CLAIM` (défaut `groups`) et dans les rôles OIDC ; sans OIDC, tout humain est administrateur.
  - Routes `GET /v1/system/licence`, `PUT /v1/system/flags/{flag_key}` (409 si verrouillé, 403 hors groupe), `licensing` dans `/healthz`.
- **Rapport automatique sur Trimtab lui-même** (`src/reporting/`) : audité (filtre anti-fuite `exec::redact`, champs bornés), vérifié (reproduction, version en service, empreinte SHA-256 anti-doublon), documenté (corps Markdown prêt). Publication par l'agent avec sa propre identité GitHub : issue publique pour un bug, **GitHub Security Advisory privé** pour une faille (URL d'issue refusée).
  - Obligatoire et verrouillé en édition personnelle ; coupé par défaut en édition commerciale, activable par le groupe administrateur.
  - 3 outils MCP (`report_trimtab_issue`, `confirm_trimtab_report`, `list_trimtab_reports`, **44 outils** au total), routes `/v1/system/reports`, `instructions` au handshake MCP et règles JIT `trimtab.self_report.*` (`must`) dans chaque `get_task_context`.
- **Onboarding du premier lancement** : 4 étapes (bienvenue, édition, rapport automatique, acceptation) ; acceptation par un humain uniquement, version des conditions `1.8.1` (`POST /v1/system/onboarding/accept`).
- **Vue « Licence & confiance »** : édition, flags avec interrupteurs (verrouillés en or), modules, historique des rapports ; puce d'édition dans la barre latérale et bandeau « Rapport automatique actif » sur la vue d'ensemble.
- Essais : lot `tests/lot17_v1_8_1_licence_reports.rs` et essais unitaires `licensing` / `reporting`.

### Modifié
- **Refonte visuelle Noir, Blanc, Or, Violet** (`tokens.css` réécrit, nouvelle couche `@layer experience`) : violet pour l'action et le focus, or pour la signature et les états de confiance, dégradé de marque or → violet, fond noir absolu ou blanc papier, contrastes AA, transitions de vues respectant `prefers-reduced-motion`.
- `ActorContext` porte les groupes OIDC vérifiés.

### Non inclus
- Les tables `instance_settings`, `feature_flag_overrides` et `trimtab_reports` sont sauvegardées par le snapshot SQLite mais pas encore par l'export JSON portable.

## [1.8.0] — 2026-12-11

### Ajouté
- **OpenPencil headless embarqué dans l'image Docker** (étape `openpencil` du `Dockerfile`) : `openpencil-desktop` et `op` **v0.9.1** (MIT) copiés dans `/usr/local/bin`, exécutés sous l'utilisateur `trimtab` (uid 10001), aucun port ouvert ni jeton.
  - Version et empreintes en `ARG` (`OPENPENCIL_VERSION`, `OPENPENCIL_DESKTOP_SHA256`, `OPENPENCIL_CLI_SHA256`) vérifiées par `sha256sum -c` : le build échoue au moindre écart.
    - `openpencil-desktop-linux-x86_64.tar.gz` : `e5d04445a9fc3094083978fb8b5ce8c0f80a127b4ed32af590ca394af5d312a1`
    - `op-cli-linux-x86_64.tar.gz` : `a7a7b5f8b0a12a1e2a2112fb63b797dc54b0618a0cced88e3fbcff3f60519dff`
  - Rendu GL logiciel pour `design_screenshot` sans GPU ni écran (Mesa llvmpipe, EGL *surfaceless*) : `libfontconfig1`, `fonts-dejavu-core`, `libegl1`, `libgl1-mesa-dri`, contrôlés par `ldd` au build.
  - `--build-arg WITH_OPENPENCIL=false` construit l'image sans OpenPencil ni bibliothèques GL.
  - Cible d'essai `openpencil-check` (jamais publiée) : exécute le lot 16 avec le vrai binaire dans le runtime.
  - Licence MIT et notices de polices copiées sous `/usr/share/doc/openpencil/` ; `NOTICE` complété.
  - Procédure de montée de version d'OpenPencil : README, recette H.3.
- **Mode réel du studio partout** : `design_status` indique `headless` (binaire présent, GUI absente) avec la raison et la version détectée ; `/healthz` expose par projet `state` (`disabled` / `headless` / `live` / `unreachable`, sans sonde réseau), `binary` et `version` ; `trimtab doctor` affiche `projet:headless(ro, openpencil 0.9.1)`.
- **Détection de version bornée** (5 s, mise en cache, préchauffée au démarrage de `serve`) : poignée de main `initialize` headless sur un `.op` minimal temporaire, repli `op --version`. `openpencil-desktop --version` ouvre une fenêtre et échoue sans écran : il n'est pas utilisé.
- Exemple `docs/exemples/carte.op` et bloc commenté « headless en conteneur » dans `packs/default/design.example.yaml`.
- Essais : lot `tests/lot16_v1_8_openpencil_headless.rs` (bascule auto vers headless avec stub, essai réel sauté proprement sans binaire, erreur de porte inconnue), essai unitaire de bascule dans `design::openpencil`, étapes CI de présence et de version des binaires dans l'image.

### Modifié
- **Runtime Debian 13 « trixie » épinglé par digest** (au lieu de `bookworm-slim` non épinglé) : OpenPencil exige glibc ≥ 2.39.
- **`mcp_url: auto` sans fichier de découverte** (`~/.openpencil/.op-mcp-port` absent, cas du conteneur) : plus d'essai réseau vers `127.0.0.1:3100`, bascule directe en headless, sans erreur bloquante ni lecture du secret `token_env`.
- **`record_evidence` sur une porte inconnue** : le message liste désormais les portes valides du protocole du projet.
- **`trimtab doctor` ne crée plus de base** : lancé hors du dossier de travail (défaut relatif `./data/trimtab.db`), il signale « base absente … (non créée par doctor) » avec le chemin absolu au lieu de créer `./data/trimtab.db` dans le dossier courant.
- `trimtab design status` affiche la version détectée.

### UI (peaufinage, sans refonte)
- Contrastes WCAG AA : `--soft` passe à 5,3:1 (sombre) et 4,5:1 (clair) sur les panneaux, `--muted` clair renforcé.
- Focus clavier visible sur les liens, résumés et zones à `tabindex` ; contour transparent à la place de `outline: none` pour le mode Contraste élevé, et bloc `forced-colors` pour les états actifs.
- États vides : un texte contenant du `code` ou un lien n'est plus découpé ligne par ligne (carte Studio Design).
- Teintes d'accent unifiées (pastille de navigation active, badges et filtres suivent `--accent` en clair, sombre et OKLCH).
- Accent « or » discret inspiré de [CloudToDoor](https://cloudtodoor.fr) (sélection de texte, lien de pied de barre latérale).

## [1.7.0] — 2026-12-10

### Ajouté
- **Moteur d'exécution de commandes distantes Zero Trust (`src/exec/`, `src/pack/exec.rs`, migration `0004_exec_runs.sql`)** :
  - Désactivé par défaut (*fail-closed*, `enabled: false`) tant qu'aucun `exec.yaml` valide n'est déclaré dans le pack projet (modèle générique `packs/default/exec.example.yaml`, validation via `trimtab validate-pack`).
  - Interface découplée `trait ExecTransport: Send + Sync` avec implémentation prioritaire **`SshExecTransport`** durcie : clé privée Ed25519 / certificat SSH chargé **exclusivement via `<VAR>_FILE`** en fichier éphémère `0600` (effacé et écrasé au `Drop`), `StrictHostKeyChecking=yes` avec empreinte `known_host_fingerprint` épinglée (`SHA256:...` vérifié cryptographiquement ou clé publique OpenSSH), mode non-interactif (`BatchMode=yes`, zéro forwarding, timeout strict avec `kill_on_drop`).
  - Politique à 3 classes (`src/exec/policy.rs`) : `read_only` (allowlist stricte sans métacaractères shell, liée à une `task_id` active détenue par la session), `write` (`become: false`, approbation humaine bloquante obligatoire) et `privileged` (`become: true` / `sudo -n`, refusé si `allow_become: false`, sinon approbation humaine explicite obligatoire).
  - Intégrité cryptographique & anti-rejeu : empreinte `command_sha256` recalculée et vérifiée à l'approbation, usage unique atomique (`consumed_at IS NULL`), expiration TTL stricte, contrainte SQLite `CHECK (approved_by IS NULL OR approved_by_role = 'human')`, liaison automatique à une `user_wait` bloquante.
  - Filtre anti-fuite de secrets obligatoire (`src/exec/redact.rs`, 0 dépendance regex) masquant Bearer/JWT, clés privées PEM, `ghp_`/`github_pat_`, `SCW*`, OpenBao `hvs.`/`s.`, `AKIA*`, `glpat-`, `sk-` et paires `*_SECRET*`/`*_TOKEN*`/`PASSWORD=` avant persistance SQLite et retour MCP/REST, avec troncature UTF-8 bornée (`64 KiB` par défaut).
  - **3 outils MCP** (`exec_run`, `exec_status`, `exec_list`, **41 outils MCP** au total), routes REST (`/v1/projects/{id}/exec*` et `/api/projects/{id}/exec*` avec `approve`/`reject` réservés au rôle `human` + pont de résolution `user_wait`), événements SSE (`exec.pending`, `exec.approved`, `exec.finished`, `exec.rejected`), métriques Prometheus (`trimtab_exec_runs_total`, `trimtab_exec_pending_approvals`, `trimtab_exec_duration_seconds`), sauvegarde/restauration JSON incluant `exec_runs`, et UI Apple HIG (carte d'approbation dans la Boîte d'attentes avec badge rouge `BECOME / SUDO`, commande monospace, SHA-256, compte à rebours TTL, boutons `Approuver & Exécuter` / `Refuser` et panneau dédié **Exécutions** avec `stdout`/`stderr` pliables).
  - Tests unitaires (10 nouveaux tests `pack::exec`, `exec::policy`, `exec::redact`, `exec::transport`) et suite d'intégration dédiée `tests/lot_exec.rs` (3 scénarios complets : fail-closed, `read_only` + redaction + métacaractères/denied, `become: true`/`write` + blocage auto-approbation `agent` 403 + approbation `human` + anti-rejeu 409 + intégrité SHA-256 409 + expiration TTL 410 + SSE + `/metrics` + backup/restore + UI — **131 tests verts, 0 échec, 0 warning `clippy`** dans `trimtab-dev`).

## [1.6.0] — 2026-12-10

### Ajouté
- **Studio de design vectoriel local-first 100 % Rust (`src/design/`, ADR D016)** intégré à **[`ZSeven-W/openpencil`](https://github.com/ZSeven-W/openpencil)** (`v0.9.x`, licence MIT, moteur pur Rust `wgpu` + `jian-render` + `jian-text` + PDF `krilla`, format JSON `.op` Git-first) :
  - Trait découplé `DesignAdapter: Send + Sync` et moteur `DesignEngine` injecté dans `AppState` (mode dégradé propre `disabled` | `unreachable` | `live` | `headless` sans jamais bloquer Trimtab ni contourner `ProtocolEngine`).
  - `OpenPencilAdapter` à double transport :
    1. **Live HTTP MCP** (`POST /mcp` avec auto-découverte JSON de `~/.openpencil/.op-mcp-port`, ping identitaire `openpencil-mcp`, handshake `initialize` et en-tête `X-OpenPencil-Token` ou secret `token_env` / `*_FILE`).
    2. **Repli Headless file-backed** (`openpencil-desktop --mcp <path.op>`, JSON-RPC NDJSON stdio avec timeout strict et 0 Mo de RAM au repos) + import `.fig` natif via `op import:figma`.
- **Configuration multi-projets & sécurité stricte (`src/pack/design.rs`)** :
  - Support déclaratif via `packs/<projet>/design.yaml` (`files.design`) ou bloc inline `design:` dans `pack.yaml` (modèle `packs/default/design.example.yaml`).
  - `read_only: true` par défaut (bloque `design_apply`, `design_import_figma`, les écritures disque et les outils bruts mutatifs).
  - Confinement disque anti-path-traversal par canonicalisation sur `workspace_roots` et `TRIMTAB_DESIGN_ROOT` (`/design`), plus politique allowlist/denylist sur `design_call_raw`.
- **Façade MCP curatée (`src/mcp/mod.rs`)** : 9 outils compacts scopés par `project_id` (**38 outils MCP** au total) — `design_status`, `design_list_files`, `design_inspect`, `design_screenshot` (avec `record_evidence` automatique optionnel), `design_apply`, `design_lint`, `design_export_code`, `design_import_figma`, `design_call_raw`.
- **API HTTP REST, OpenAPI 3.1, `/healthz`, CLI & Micro-UI** :
  - 9 endpoints sous `/v1/projects/{project_id}/design/*` (`src/api/design_handlers.rs`, portant le contrat OpenAPI à **81 routes**), résumé léger `design` dans `/healthz`.
  - Sous-commandes CLI `trimtab design {status,files,inspect,screenshot,lint,export-code,import-figma}` (`src/cli/design.rs`) et sonde non bloquante dans `trimtab doctor`.
  - Encart léger **Studio Design** dans le tableau de bord de la Micro-UI embarquée (statut OpenPencil + fichiers `.op` détectés, 0 CDN, 0 dépendance).
- **Tests (`tests/lot15_v1_6_design.rs`)** : serveur mock JSON-RPC HTTP avec vérification `X-OpenPencil-Token`, stubs headless/CLI portables Linux & Windows, tests `disabled`/`unreachable`, `read_only`, path traversal, timeout, `record_evidence` SQLite et intégration MCP/OpenAPI/UI (**118 tests verts**, 0 warning `clippy`).

## [1.5.2] — 2026-12-09

### Corrigé & amélioré
- Résolution complète du nom d'utilisateur OIDC (Zitadel, Keycloak, IdP standards) via `userinfo_endpoint` caché (TTL/LRU borné, vérification `sub`, sans altération du rôle D010) et lecture UTF-8 de `id_token` côté UI.
- Passe UX/UI responsive multi-écrans (Ultrawide `100 %` sur Kanban/Graphe → Tablette → Mobile avec sidebar off-canvas et tiroir `<dialog>` plein écran).

## [1.5.1] — 2026-12-09

### Modifié
- Modularisation de l'UI embarquée (`tokens.css`, `components.css`, `app.js` via `include_str!`), Top Layer natif (`<dialog>`, `[popover]`), couleurs `oklch`, `corner-shape: squircle`, `@container` queries, switches `role="switch"`, tri `aria-sort` et combobox filtrable.

## [1.5.0] — 2026-12-09

### Modifié
- Refonte UX/UI inspirée Apple HIG (thèmes *Obsidian Pro* & *Porcelain*, palette **Spotlight `⌘K`**, tiroir latéral inspecteur de tâche, vue Tableau/Liste).

## [1.4.2] — 2026-12-08

### Corrigé & amélioré
- Correctif rendu WebGL2/WebGPU 3D grands graphes (clipping plan proche, centroïdes 3D, double passe `baseEdges`/`focusEdges`, anti-collision AABB).
- Parcours guidé 1-clic des portes humaines (`user_wait`) et transitions jusqu'à `clos`.

## [1.4.1] — 2026-12-07

### Ajouté
- Temps réel natif SSE (`GET /v1/projects/{project_id}/events`) + client UI `EventSource` sans polling.
- Sauvegarde atomique à chaud SQLite WAL (`VACUUM INTO`) + export/restauration JSON portable (`trimtab backup`/`restore`).
- Exposition MCP `release_task` et alignement `session_id`.
