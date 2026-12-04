# Trimtab

Moteur multi-projets de protocole déterministe, gestionnaire de graphe de code (SQLite WAL + Qdrant), synchronisateur de dépôts multi-forges (9 providers) et conseiller cognitif optionnel en lecture seule — conçu pour un workflow **100 % Docker Desktop** sans bind-mount de dépôts locaux.

> Licence privée — Tous droits réservés (Thibaut CHOPPY). Voir [LICENSE](LICENSE).

## Démarrage rapide (Docker Desktop)

```powershell
# Démarrer Trimtab (image minimale) + Qdrant
docker compose up -d --build

# Interfaces immédiates
# - Micro-UI web : http://127.0.0.1:7420/
# - OpenAPI 3.1  : http://127.0.0.1:7420/openapi.json
# - MCP HTTP     : http://127.0.0.1:7420/mcp
# - Santé        : http://127.0.0.1:7420/healthz
curl http://127.0.0.1:7420/healthz
```

## Utilisation CLI sous Windows (`trimtab.cmd`)

Le micro-wrapper `trimtab.cmd` exécute `trimtab` directement dans le conteneur actif (`docker compose exec -T`), sans toolchain Rust locale :

```powershell
# État et validation des packs
.\trimtab.cmd status --json
.\trimtab.cmd validate-pack --json

# Pilier 1 : Tâches, Paquet JSON Just-In-Time, Attentes (human) et Inbox
.\trimtab.cmd task create --project default --title "Exemple" --profile standard --json
.\trimtab.cmd task context --project default default-T-0001 --json
.\trimtab.cmd task urgent --project default default-T-0001 --version 1 --title "Urgence" --json
.\trimtab.cmd wait resolve --project default default-W-0001 --as-human --note "OK" --json
.\trimtab.cmd inbox add --project default --title "Idée annexe" --json

# Pilier 2 : Graphe de code (tree-sitter + clone éphémère) & Mémoire Qdrant
.\trimtab.cmd graph reindex --project default --repo core --url https://git.local/org/core.git --json
.\trimtab.cmd graph impact --project default calculate_score --depth 2 --json
.\trimtab.cmd memory search --project default "décision architecture" --json

# Pilier 3 : Conseiller cognitif optionnel (lecture seule, advisory_only: true)
.\trimtab.cmd advisor triage-inbox --project default --json
.\trimtab.cmd advisor review --project default default-T-0001 --json

# Pilier 4 : Dépôts & Réplication événementielle (9 providers Git)
.\trimtab.cmd repo status --project default --json
.\trimtab.cmd repo sync --project default --repo core --ref-name refs/heads/main --json

# Générateur bootstrap minimaliste AGENTS.md / CLAUDE.md
.\trimtab.cmd bootstrap --project default --target agents
```

## Développement, qualité et tests (100 % Docker)

```powershell
docker compose --profile dev run --rm trimtab-dev bash -c "cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test"
```

## Multi-projets et secrets `*_FILE`

- Placez un dossier par projet sous `packs/<project_id>/pack.yaml` (ou montez un répertoire via `TRIMTAB_PACKS_DIR`).
- Chaque projet dispose de son propre préfixe Qdrant (`trimtab_<project_id>`).
- Tout secret accepte la variante `<VAR>_FILE` (compatible Docker secrets et OpenBao) en priorité sur `<VAR>`.

## Arrêt propre

```powershell
docker compose down
```
