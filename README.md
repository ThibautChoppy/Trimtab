<p align="center">
  <img src="docs/assets/hero-banner.jpg" alt="Trimtab — Deterministic AI Agent Governance & Code Graph Engine" width="100%">
</p>

<h1 align="center">Trimtab</h1>

<p align="center">
  <strong>Trimtab garde vos agents IA (Claude, Cursor, Codex, Antigravity…) dans un flux déterministe : tâches, portes de preuve et validations humaines non contournables.</strong><br>
  Il leur sert le juste contexte au bon moment — graphe de code AST, mémoire vectorielle et vaults Obsidian — dans un binaire Rust léger, sans CDN, en local comme sur serveur souverain.
</p>

<p align="center">
  <a href="CHANGELOG.md"><img src="https://img.shields.io/badge/version-v1.8.1-8B5CF6?style=flat-square" alt="Version v1.8.1"></a>
  <a href="https://github.com/ThibautChoppy/Trimtab/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/ThibautChoppy/Trimtab/ci.yml?branch=main&style=flat-square&label=CI" alt="CI Status"></a>
  <img src="https://img.shields.io/badge/Rust-unsafe%20forbid-F97316?style=flat-square&logo=rust&logoColor=white" alt="Rust unsafe forbid">
  <img src="https://img.shields.io/badge/MCP-44%20outils-6366F1?style=flat-square" alt="MCP 44 outils">
  <img src="https://img.shields.io/badge/Docker-100%25%20reproductible-2496ED?style=flat-square&logo=docker&logoColor=white" alt="Docker">
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-PolyForm%20Noncommercial%201.0.0-10B981?style=flat-square" alt="PolyForm Noncommercial 1.0.0"></a>
  <a href="COMMERCIAL-LICENSE.md"><img src="https://img.shields.io/badge/usage%20commercial-Licence%20dédiée-8B5CF6?style=flat-square" alt="Licence commerciale"></a>
  <a href="https://cloudtodoor.fr"><img src="https://img.shields.io/badge/by-CloudToDoor.fr-0B0E14?style=flat-square&logo=cloudflare&logoColor=22D3EE" alt="CloudToDoor"></a>
</p>

<p align="center">
  <a href="#galerie">Galerie</a> ·
  <a href="#demarrage-rapide">Démarrage rapide</a> ·
  <a href="#apercu-de-linterface">Aperçu UI</a> ·
  <a href="#architecture--fonctionnement">Architecture</a> ·
  <a href="#guide-5-minutes">Guide 5 minutes</a> ·
  <a href="#recettes-pretes-a-copier">Recettes</a> ·
  <a href="#ecosysteme-cloudtodoor">CloudToDoor</a> ·
  <a href="#licence-securite--contributions">Licence</a>
</p>

<a id="galerie"></a>
<p align="center">
  <img src="docs/captures/graphe-code-2d.png" alt="Trimtab — Graphe de code 2D multi-dépôts : 30 660 nœuds rendus en WebGL2, lentille Dépôts et halos par dépôt" width="100%">
  <br>
  <sub><em>Graphe de code vivant : 30 660 nœuds multi-dépôts rendus en WebGL2, sans CDN — lentille « Dépôts » et halos par dépôt.</em></sub>
</p>

<table>
  <tr>
    <td width="33%" valign="top">
      <img src="docs/captures/carte-vectorielle-3d.png" alt="Nuage vectoriel du code projeté en UMAP 3D" width="100%">
      <br><sub><strong>Nuage 3D</strong> — embeddings 4096D du code en UMAP 3D, communautés Louvain nommées.</sub>
    </td>
    <td width="33%" valign="top">
      <img src="docs/captures/carte-vectorielle-bi-espace.png" alt="Carte vectorielle Bi-Espace : code et vaults Obsidian dans le même espace UMAP 2D" width="100%">
      <br><sub><strong>Bi-Espace</strong> — code et vaults Obsidian dans un même nuage : dérive code ↔ doc visible d'un coup d'œil.</sub>
    </td>
    <td width="33%" valign="top">
      <img src="docs/captures/carte-vectorielle-vaults.png" alt="Carte vectorielle de l'espace Vaults : notes Obsidian regroupées par communautés" width="100%">
      <br><sub><strong>Vaults</strong> — la mémoire documentaire, regroupée en communautés thématiques.</sub>
    </td>
  </tr>
</table>

<a id="demarrage-rapide"></a>
## Démarrage rapide

Seul prérequis : Docker (Desktop ou Engine + Compose).

```bash
git clone https://github.com/ThibautChoppy/Trimtab.git && cd Trimtab
cp .env.example .env
docker compose up -d --build
```

Puis ouvrez `http://127.0.0.1:7420/` (interface) et branchez vos agents sur `http://127.0.0.1:7420/mcp`. Pas à pas détaillé, Windows compris : [Guide 5 minutes](#guide-5-minutes).

---

> **Pourquoi « Trimtab » ?** Sur un navire ou un avion, le *trim tab* (compensateur) est une minuscule surface placée à l'arrière du gouvernail : un effort minime suffit à orienter toute la masse sans dérive. **Trimtab** joue ce rôle auprès de vos agents IA (Claude, Antigravity, Cursor, Codex, etc.) : un noyau procédural 100 % déterministe, léger et non contournable qui cadre le flux, prémâche le contexte juste-à-temps et garde l'humain aux commandes.
>
> **Conçu par [Thibaut CHOPPY](https://github.com/ThibautChoppy) dans le cadre de [CloudToDoor](https://cloudtodoor.fr)** — *Source-Available (double licence)* : **gratuit** pour tout usage privé, personnel, académique ou non commercial ([`PolyForm Noncommercial 1.0.0`](LICENSE)), **licence commerciale** requise pour tout usage professionnel ou en entreprise ([`COMMERCIAL-LICENSE.md`](COMMERCIAL-LICENSE.md)).

---

## En un coup d'œil

| Capacité | Détails clés |
|---|---|
| **1. Noyau Protocole Déterministe** | Machine à états (`triage → plan → execution → verification → clos`), portes vérifiées (`record_evidence`), boîte d'attentes humaine non contournable (`human` vs `agent`), Inbox, interruptions Push/Pop, contexte JSON *Just-In-Time* (JIT). |
| **2. Graphe AST & Mémoire Sémantique** | Indexation incrémentale **Tree-sitter 9 langages** (Rust, TS, JS, Python, Go, C, C++, Java, C#) sans bind-mount de dépôt, **Qdrant** scopé par projet, pont **multi-vaults Obsidian**, visualiseur **WebGPU / WebGL2** 2D/3D (UMAP/PCA, communautés Louvain, blast radius, dérive Code ↔ Doc). |
| **3. Conseiller Cognitif & Tech Radar** | Strictement en lecture seule (`advisory_only: true`) : *Catching JiT Tests*, revue avocat du diable, triage Inbox, Catalogue de Ressources approuvées, veille technologique et gestion VRAM **LM Studio / Ollama**. |
| **4. Réplication Multi-Forges (9 providers)** | Forgejo, GitHub, GitLab, Gitea, Codeberg, Bitbucket, Azure DevOps, Gogs, Generic Git — webhooks HMAC, clones éphémères `tmpfs`, garde-fou anti-force-push sur divergence. |
| **5. Studio Design Local-First (V1.6.0)** | Façade MCP compacte de **9 outils `design_*`** vers [`ZSeven-W/openpencil`](https://github.com/ZSeven-W/openpencil) (100 % Rust, `wgpu`, fichiers `.op` Git-first), double transport Live HTTP + Headless 0 Mo RAM, `read_only` par défaut. |
| **6. Exécution Distante Zero Trust (V1.7.0)** | Transport SSH Ed25519 durci (`*_FILE` uniquement, empreinte `known_host_fingerprint` épinglée), 3 classes (`read_only` / `write` / `privileged` `BECOME`), approbation humaine obligatoire avec `command_sha256`, TTL anti-rejeu et redaction anti-fuite de secrets. |

---

<a id="apercu-de-linterface"></a>
## Aperçu de l'interface embarquée (0 CDN · Temps réel SSE)

### Poste de pilotage, Kanban & Boîte d'attentes Zero Trust
*Interface inspirée Apple HIG (thèmes **Obsidian Pro** & **Porcelain**), palette Spotlight `⌘K`, suivi SSE temps réel (« En direct »), KPI instantanés et validation humaine 1-clic.*

<p align="center">
  <img src="docs/assets/screenshot-cockpit.png" alt="Trimtab — Poste de pilotage, tâches et boîte d'attentes bloquantes" width="100%">
</p>

### Graphe de code vectoriel — 2D, 3D & recherche instantanée
*Rendu instancié WebGPU / WebGL2 jusqu'à 35 000+ nœuds à 60 fps, sans CDN externe : communautés Louvain, enveloppes convexes, nommage TF-IDF hors-ligne, lentilles d'architecture et onde d'impact.*

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/captures/graphe-code-reglages.png" alt="Graphe de code avec le panneau Réglages : recherche instantanée, recherche sémantique, filtres par dépôt et par type de symbole" width="100%">
      <br><sub><strong>Réglages &amp; filtres</strong> — recherche instantanée ou sémantique, filtres par dépôt et par type de symbole.</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/captures/graphe-code-3d.png" alt="Vue orbitale 3D du graphe de code" width="100%">
      <br><sub><strong>Vue orbitale 3D</strong> — le même graphe en volume, navigable à la souris.</sub>
    </td>
  </tr>
</table>

### Carte vectorielle & Télescope sémantique
*Embeddings 4096D projetés en UMAP 2D/3D, communautés Louvain nommées, voisinage k-NN : le Télescope projette une requête en langage naturel et révèle ses plus proches voisins, code **et** documentation (nuages 3D, Bi-Espace et Vaults : voir [la galerie en tête](#galerie)).*

<p align="center">
  <img src="docs/captures/carte-vectorielle-telescope.png" alt="Carte vectorielle UMAP 2D : le Télescope sémantique projette « authentification OIDC » et affiche ses plus proches voisins code et doc" width="100%">
  <br>
  <sub><em>Requête « authentification OIDC » : le code et la documentation qui en parlent s'allument ensemble.</em></sub>
</p>

### Conseiller IA & Veille Tech Radar
*Deux piliers strictement en lecture seule (`advisory_only: true`) : l'IA suggère, l'humain décide.*

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/captures/conseiller-ia.png" alt="Bandeau Conseiller IA : JiT Catching Tests, Avocat du diable, Contradictions Vault, Brief de reprise, Triage Inbox" width="100%">
      <br><sub><strong>Conseiller IA</strong> — JiT Catching Tests, avocat du diable, contradictions du vault, brief de reprise et triage de l'Inbox.</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/captures/veille-tech-radar.png" alt="Veille et Outils : catalogue de ressources approuvées et découvertes Tech Radar à trier" width="100%">
      <br><sub><strong>Veille &amp; Tech Radar</strong> — catalogue approuvé et découvertes à trier en un clic : ressource, tâche ou ignorer.</sub>
    </td>
  </tr>
</table>

### Studio Design OpenPencil headless
*OpenPencil v0.9.1 embarqué dans l'image Docker : mode headless, lecture seule par défaut, aucun port ouvert (voir la recette F dans [Recettes prêtes à copier](#recettes-pretes-a-copier)).*

<p align="center">
  <img src="docs/captures/studio-design-headless.png" alt="Carte Studio Design en mode headless : OpenPencil v0.9.1, lecture seule, aucun port ouvert" width="80%">
</p>

---

<a id="architecture--fonctionnement"></a>
## Architecture & fonctionnement

<p align="center">
  <img src="docs/assets/architecture.svg" alt="Architecture globale Trimtab — Moteur Rust déterministe, 4 piliers, MCP et Zero Trust" width="100%">
</p>

### Cycle de vie déterministe & portes humaines non contournables

```mermaid
flowchart LR
    T["triage"] --> P["plan"]
    P -->|"portes: plan_valide + user_wait"| E["execution"]
    E -->|"portes: fmt, clippy, tests"| V["verification"]
    V -->|"portes: push, docs, validation"| C["clos"]

    E -. "interruption urgente" .-> S["suspendue (Push/Pop)"]
    S -. "reprise" .-> E

    E -. "write / BECOME / décision" .-> W["en_attente_utilisateur"]
    W -->|"approbation rôle human uniquement (OIDC/JWKS)"| E

    style W fill:#451A03,stroke:#F59E0B,color:#FEF3C7
    style C fill:#052E16,stroke:#10B981,color:#D1FAE5
```

### Séquence Agent IA ↔ Trimtab MCP ↔ Opérateur Humain

```mermaid
sequenceDiagram
    autonumber
    participant Agent as Agent IA (Claude / Cursor / Antigravity)
    participant MCP as Trimtab MCP (POST /mcp)
    participant DB as SQLite WAL + Qdrant
    participant Human as Opérateur Humain (UI / OIDC)

    Agent->>MCP: claim_task + get_task_context (JIT)
    MCP->>DB: Charge règles, portes suivantes, AST & mémoire scopés
    DB-->>MCP: Paquet JSON compact
    MCP-->>Agent: Contexte exact de l'étape courante

    Agent->>MCP: exec_run (write / become: true) ou open_wait
    MCP->>DB: Crée user_wait bloquante + empreinte command_sha256
    MCP-->>Human: Événement temps réel SSE (badge BECOME / attente)

    Note over Agent,MCP: Un acteur de rôle "agent" reçoit HTTP 403 s'il tente d'auto-approuver.

    Human->>MCP: Approbation cryptographique (rôle human)
    MCP->>DB: Vérifie SHA-256 + TTL + usage unique atomique
    MCP-->>Agent: Résultat vérifié et redacté (zéro fuite de secret)
```

---

<a id="guide-5-minutes"></a>
## Guide 5 minutes (sans connaître Docker, OpenBao ni Zitadel)

### Étape 1 — Prérequis (1 seule installation)
Installez **Docker Desktop** (Windows/macOS) ou **Docker Engine + Compose** (Linux). Aucune installation de Rust n'est nécessaire.

### Étape 2 — Démarrer Trimtab en 1 commande
À la racine du dépôt :

```powershell
# 1. Copier la configuration par défaut (mode solo local)
Copy-Item .env.example .env

# 2. Construire et démarrer Trimtab + Qdrant
docker compose up -d --build
```

*(Sous Linux/macOS : `cp .env.example .env && docker compose up -d --build`.)*

### Étape 3 — Vérifier que tout est vert
```powershell
# Auto-diagnostic complet en 1 commande (Linux/macOS : docker compose exec -T trimtab trimtab doctor)
.\trimtab.cmd doctor
```

Points d'accès immédiats :
- **Interface Web (Poste de pilotage & Admin)** : `http://127.0.0.1:7420/`
- **Santé JSON** : `http://127.0.0.1:7420/healthz`
- **Métriques Prometheus / VictoriaMetrics** : `http://127.0.0.1:7420/metrics`
- **Contrat OpenAPI 3.1** : `http://127.0.0.1:7420/openapi.json`
- **Endpoint MCP HTTP (44 outils agents IA)** : `http://127.0.0.1:7420/mcp`

### Étape 4 — Créer votre premier projet en 10 secondes (UI Web ou CLI + Vault Obsidian)
- **Depuis l'UI Web (sans éditer de YAML)** : ouvrez `http://127.0.0.1:7420/`, cliquez sur **+ Projet** (**Projets & Setup**), suivez le parcours guidé en 6 étapes (gouvernance, règles sécurité, dépôts Git, vaults Obsidian, catalogue de ressources, inférence LM Studio/Ollama/OpenAI) avec validation live et rechargement à chaud, puis copiez en 1 clic `AGENTS.md` / `CLAUDE.md` et le snippet MCP.
- **Depuis la CLI avec Vault Projet Obsidian prêt à ouvrir** :
```powershell
# Instancie .env, packs/mon-projet/ ET un Vault Obsidian complet (templates/project-vault/)
docker compose --profile dev run --rm trimtab-dev cargo run -- init --project mon-projet --name "Mon Projet" --vault ./mon-vault-obsidian
```
Ouvrez ensuite `./mon-vault-obsidian` dans Obsidian (*Ouvrir un dossier comme coffre*).

---

<a id="recettes-pretes-a-copier"></a>
## Recettes prêtes à copier

### A. Activer l'authentification OIDC / Zitadel (Web PKCE + rôles `human`/`agent`)
1. Dans **Zitadel** (ou Keycloak / tout IdP OIDC standard), créez un projet avec les rôles `human` et `agent`, et une application **User Agent (PKCE)** :
   - **Redirect URI** : `https://<votre-trimtab>/auth/callback` (ou `http://127.0.0.1:7420/auth/callback` en local)
   - Activez **Access Token JWT** et l'inclusion des rôles (`urn:zitadel:iam:org:project:roles`).
2. Dans `.env` :
   ```env
   TRIMTAB_OIDC_ISSUER=https://auth.votre-domaine.tld
   TRIMTAB_OIDC_CLIENT_ID=<client_id_pkce>
   TRIMTAB_OIDC_ROLE_CLAIM=urn:zitadel:iam:org:project:roles
   TRIMTAB_OIDC_HUMAN_ROLE=human
   TRIMTAB_OIDC_AGENT_ROLE=agent
   ```
3. Redémarrez (`docker compose up -d`) et vérifiez avec `.\trimtab.cmd doctor`.
   - L'UI bascule automatiquement sur **« Se connecter (OIDC PKCE) »** et l'option CLI `--as-human` en écriture SQLite directe est verrouillée automatiquement.

### B. Secrets OpenBao / Docker secrets (`*_FILE`), Multi-Vaults & Qdrant externe
- **Secrets `*_FILE`** : montez votre répertoire de secrets en lecture seule via `TRIMTAB_SECRETS_DIR=/chemin/secrets` (`/run/secrets:ro`). Pour toute variable `MON_SECRET`, Trimtab lit `MON_SECRET_FILE` en priorité.
- **Multi-vaults Obsidian & lecture MCP sécurisée** : montez vos vaults via `TRIMTAB_VAULT_DIR=/chemin/vaults` (`/vault:ro`), déclarez `vaults:` (`[{ id, name, path, role }]`) dans `pack.yaml`, puis :
  ```bash
  curl -X POST http://127.0.0.1:7420/v1/projects/<projet>/memory/index-vault -H "Content-Type: application/json" -d '{"all": true}'
  curl "http://127.0.0.1:7420/v1/projects/<projet>/vault/list?vault_id=principal&prefix=01-Plan"
  curl "http://127.0.0.1:7420/v1/projects/<projet>/vault/read?vault_id=principal&path=00-Accueil.md"
  ```
- **Qdrant externe** :
  ```bash
  TRIMTAB_QDRANT_URL=http://qdrant-externe:6333 \
    docker compose --profile external-qdrant up -d trimtab-external-qdrant
  ```
- **Instances isolées sur la même machine** : aucun `container_name` figé ; utilisez `docker compose -p trimtab-test -e TRIMTAB_PORT=7421 up -d`.

### C. Graphe AST + Qdrant, Catalogue de Ressources & Tech Radar
```bash
# Ré-indexer tous les dépôts ayant codegraph.enabled: true
curl -X POST http://127.0.0.1:7420/v1/projects/<projet>/graph/reindex -H "Content-Type: application/json" -d '{"all": true}'

# Recherche AST ou sémantique filtrée (aussi en MCP : graph_search / graph_semantic_search)
curl "http://127.0.0.1:7420/v1/projects/<projet>/graph/search?q=token&language=rust&path_prefix=src/security/"
curl "http://127.0.0.1:7420/v1/projects/<projet>/graph/semantic-search?q=verification%20jwt&language=rust"

# Scan Tech Radar en lecture seule (advisory_only: true)
curl -X POST http://127.0.0.1:7420/v1/projects/<projet>/radar/scan -H "Content-Type: application/json" -d '{}'
```

### D. Inférence locale LM Studio / Ollama & gestion automatique VRAM (opt-in)
Trimtab fonctionne 100 % sans LLM (`off`). Pour activer embeddings ou Conseiller avec un serveur local (`http://host.docker.internal:1234/v1` ou `:11434`), activez en option la gestion VRAM anti-OOM dans `packs/<projet>/inference.yaml` :
```yaml
auto_manage_models: true   # défaut false (préserve les serveurs partagés)
exclusive_vram: true       # décharge les autres instances avant chargement
context_length: 8192       # LM Studio context_length / Ollama num_ctx
flash_attention: true      # LM Studio v1
```

### E. Temps réel SSE, Sauvegarde atomique & Monitoring Prometheus
- **SSE temps réel** : `GET /v1/projects/{project_id}/events` (heartbeat 25 s, reconnexion auto, compatible OIDC).
- **Sauvegarde à chaud** : `VACUUM INTO` + `PRAGMA integrity_check` + SHA-256 + instantané JSON portable (`trimtab backup` / `trimtab restore` ou `/v1/admin/backup/*`).
- **Prometheus / VictoriaMetrics** : scrapez `GET /metrics` (`trimtab_up`, `trimtab_tasks_total`, `trimtab_waits_open`, `trimtab_code_symbols`, `trimtab_exec_runs_total`, `trimtab_sqlite_db_bytes`, etc.).

### F. Studio Design local-first OpenPencil (`ZSeven-W/openpencil` v0.9.x, MIT — V1.6.0)
Activez `packs/<projet>/design.yaml` (modèle : `packs/default/design.example.yaml`) pour piloter vos fichiers `.op` / `.fig` via **9 outils MCP `design_*`** (`read_only: true` par défaut, confinement disque anti-traversal, double transport Live HTTP + Headless 0 Mo RAM, `record_evidence` SHA-256 automatique).

#### Mode headless dans l'image Docker (V1.8.0)
L'image embarque **OpenPencil v0.9.1** (`/usr/local/bin/openpencil-desktop` et `/usr/local/bin/op`) : aucun port ouvert, aucun jeton, aucun processus au repos. Chaque appel lance `openpencil-desktop --mcp <fichier.op>` (stdio) sous l'utilisateur `trimtab` (uid 10001).
- **Activation** : bloc « headless en conteneur » de `packs/default/design.example.yaml` (`enabled: true`, `workspace_roots: ["/design/<projet>"]`, `mcp_url: "auto"`, `read_only: true`) et volume monté sur `/design`. En `auto`, l'absence de `~/.openpencil/.op-mcp-port` fait basculer directement en headless, sans essai réseau.
- **Contrôle** : `design_status` renvoie `state: "headless"`, la version détectée et la raison ; `/healthz` (`design.projects[].state`, `version`) et `trimtab doctor` (`projet:headless(ro, openpencil 0.9.1)`) affichent le même mode.
- **Rendu sans GPU ni écran** : `design_screenshot` passe par Mesa llvmpipe (EGL *surfaceless*). Paquets ajoutés au runtime : `libfontconfig1`, `fonts-dejavu-core`, `libegl1`, `libgl1-mesa-dri`.
- **Runtime Debian 13 (trixie)** : les binaires OpenPencil exigent glibc ≥ 2.39.
- **Image sans studio** : `docker build --build-arg WITH_OPENPENCIL=false .` (ni OpenPencil, ni bibliothèques GL).
- **Empreintes vérifiées au build** (`sha256sum -c`, le build échoue en cas d'écart) :

  | Archive (release `v0.9.1`) | SHA-256 |
  |---|---|
  | `openpencil-desktop-linux-x86_64.tar.gz` | `e5d04445a9fc3094083978fb8b5ce8c0f80a127b4ed32af590ca394af5d312a1` |
  | `op-cli-linux-x86_64.tar.gz` | `a7a7b5f8b0a12a1e2a2112fb63b797dc54b0618a0cced88e3fbcff3f60519dff` |

- **Monter de version OpenPencil** :
  1. Télécharger les deux archives de la nouvelle release et calculer leurs empreintes (`sha256sum *.tar.gz`), en les comparant aux sommes publiées par le projet si disponibles.
  2. Mettre à jour `OPENPENCIL_VERSION`, `OPENPENCIL_DESKTOP_SHA256` et `OPENPENCIL_CLI_SHA256` en tête du `Dockerfile` (et ce tableau).
  3. Reconstruire puis vérifier : `docker build --target openpencil-check .` (essai réel `design_list_files`, `design_inspect`, `design_lint`, `design_screenshot` sous l'uid 10001), puis `docker run --rm --entrypoint op <image> --version`.
- **Licence** : MIT, texte copié dans l'image sous `/usr/share/doc/openpencil/` (voir aussi `NOTICE`).

### G. Exécution de commandes distantes Zero Trust (`exec.yaml` — V1.7.0)
Désactivée par défaut (*fail-closed*, modèle : `packs/default/exec.example.yaml`) :
- Clé SSH Ed25519 chargée exclusivement via `<VAR>_FILE` en fichier éphémère `0600` (`tmpfs`), `StrictHostKeyChecking=yes` + empreinte `known_host_fingerprint` épinglée ;
- Politique à 3 classes (`read_only`, `write`, `privileged` `BECOME / sudo -n`) avec approbation humaine obligatoire, `command_sha256`, TTL anti-rejeu et redaction automatique des secrets sur `stdout`/`stderr`.

<details>
<summary><strong>Référence rapide CLI (cliquez pour dérouler)</strong></summary>

```powershell
# Diagnostic, état et validation des packs
.\trimtab.cmd doctor
.\trimtab.cmd status --json
.\trimtab.cmd validate-pack --json

# Pilier 1 : Tâches, Paquet JIT, Attentes et Inbox
.\trimtab.cmd task create --project default --title "Exemple" --profile standard --json
.\trimtab.cmd task context --project default default-T-0001 --json
.\trimtab.cmd wait resolve --project default default-W-0001 --as-human --note "OK" --json
.\trimtab.cmd inbox add --project default --title "Idée annexe" --json

# Pilier 2 : Graphe AST + Qdrant & Multi-vaults Obsidian
.\trimtab.cmd graph reindex --project default --all --json
.\trimtab.cmd graph search --project default token --language rust --path-prefix src/ --json
.\trimtab.cmd graph impact --project default calculate_score --depth 2 --json
.\trimtab.cmd memory index-vault --project default --all --json
.\trimtab.cmd memory search --project default "décision architecture" --json

# Pilier 3 : Conseiller, Ressources & Tech Radar
.\trimtab.cmd advisor triage-inbox --project default --json
.\trimtab.cmd advisor review --project default default-T-0001 --json
.\trimtab.cmd resources list --project default --status adopte --json
.\trimtab.cmd radar scan --project default --json

# Pilier 4, Design, Bootstrap & Sauvegarde atomique
.\trimtab.cmd repo status --project default --json
.\trimtab.cmd design status --project default --json
.\trimtab.cmd bootstrap --project default --target agents
.\trimtab.cmd backup --output /data/backups/latest --format bundle --json
.\trimtab.cmd restore --input /data/backups/latest --json
```

</details>

### H. Édition, feature flags & rapport automatique (V1.8.1)

Au premier lancement, l'interface présente un **onboarding** : édition, conditions d'usage et rapport automatique. Un humain l'accepte une fois (`POST /v1/system/onboarding/accept`).

| Édition (`TRIMTAB_EDITION`) | Rapport automatique des bugs de Trimtab | Signalement des failles |
|---|---|---|
| `personal` (défaut, gratuit) | **Obligatoire**, verrouillé | **Obligatoire**, en privé |
| `commercial` | Coupé par défaut, activable par le groupe `administrateur` | Idem, réglage séparé |

- **Audité, vérifié, documenté** : l'agent appelle l'outil MCP `report_trimtab_issue`. Trimtab masque les secrets, exige une reproduction et la version en service, écarte les doublons (empreinte SHA-256) et rédige l'issue. L'agent la publie avec **sa propre identité GitHub** (`gh issue create …` fourni), puis appelle `confirm_trimtab_report`. L'instance ne détient aucun jeton.
- **Faille de sécurité** : `kind=security` part **uniquement** en GitHub Security Advisory privé ; une URL d'issue publique est refusée.
- **Obligation visible par l'agent** : `instructions` du handshake MCP et règles `trimtab.self_report.*` (niveau `must`) dans chaque paquet `get_task_context`.
- **Feature flags** (`GET /v1/system/licence`, `PUT /v1/system/flags/{clé}`) : catalogue statique évalué selon l'édition, les droits de licence (`TRIMTAB_LICENSE_ENTITLEMENTS`, `*` par défaut) et les surcharges du groupe administrateur. Les modules `module.exec`, `module.design`, `module.forge`, `module.radar` portent déjà un droit de licence pour la future licence signée.
- **Groupe administrateur** : `TRIMTAB_ADMIN_GROUP` (défaut `administrateur`), lu dans le claim `TRIMTAB_OIDC_GROUPS_CLAIM` (défaut `groups`) ou dans les rôles OIDC. Sans OIDC (poste local), tout humain est administrateur.
- Licence déclarée (`TRIMTAB_LICENSEE`, `TRIMTAB_LICENSE_ID`, `TRIMTAB_LICENSE_EXPIRES_AT`) : non vérifiée cryptographiquement en V1.8.1 (`verification: declared`).

---

## Développement, qualité & tests (100 % Docker)

```powershell
# Vérification complète sans Rust local
docker compose --profile dev run --rm trimtab-dev bash -c \
  "cargo fmt --all --check && cargo clippy --all-targets -- -D warnings && cargo test"

# Arrêt propre
docker compose down
```

---

<a id="ecosysteme-cloudtodoor"></a>
## Écosystème CloudToDoor

Trimtab est développé et maintenu par **Thibaut CHOPPY**, fondateur de **[CloudToDoor](https://cloudtodoor.fr)** — une plateforme d'IA souveraine & Cloud Zero-Trust conçue en Rust à Paris :
- **Sobriété & ingénierie Rust (EROM)** : empreinte mémoire minimale, zéro dépendance superflue, du poste local au cluster Kubernetes européen ;
- **Zero-Trust natif** : identités fédérées OIDC/Zitadel, secrets isolés OpenBao (`*_FILE`), contrôle humain non contournable ;
- **IA ouverte & maîtrisée** : compatible avec vos modèles locaux (LM Studio, Ollama, vLLM, ONNX) comme avec les fournisseurs cloud, sans verrouillage propriétaire.

Découvrir la démarche et les offres souveraines & professionnelles : **[https://cloudtodoor.fr](https://cloudtodoor.fr)**

---

<a id="licence-securite--contributions"></a>
## Licence, sécurité & contributions

- **Licence (Source-Available — Double licence)** :
  - **Gratuit** pour tout usage privé, personnel, éducatif, académique ou non commercial sous [**PolyForm Noncommercial License 1.0.0**](LICENSE) (voir [`NOTICE`](NOTICE)).
  - **Payant** pour toute utilisation commerciale, professionnelle, freelance facturée, interne en entreprise ou SaaS : voir [**COMMERCIAL-LICENSE.md**](COMMERCIAL-LICENSE.md) ou contactez-nous via **[cloudtodoor.fr](https://cloudtodoor.fr)**.
- **Sécurité** : consultez [`SECURITY.md`](SECURITY.md) pour le signalement confidentiel d'une vulnérabilité (ne pas ouvrir d'issue publique).
- **Contributions** : consultez [`CONTRIBUTING.md`](CONTRIBUTING.md) (normes Docker/Rust strictes et accord de contribution CLA).
- **Code de conduite** : la communauté suit le [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md) (Contributor Covenant 2.1) ; bugs et idées passent par les [modèles d'issues](https://github.com/ThibautChoppy/Trimtab/issues/new/choose).
