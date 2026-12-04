# Trimtab

Moteur multi-projets de protocole déterministe, gestionnaire de graphe de code (SQLite WAL + Qdrant) et synchronisateur de dépôts multi-forges, conçu pour un workflow **100 % Docker Desktop** sans bind-mount de dépôts locaux.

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

# Cycle de vie tâches & paquet JSON Just-In-Time
.\trimtab.cmd task create --project default --title "Exemple" --profile standard --json
.\trimtab.cmd task list --project default --json
.\trimtab.cmd task context --project default default-T-0001 --json
.\trimtab.cmd task urgent --project default default-T-0001 --version 1 --title "Urgence" --json

# Boîte d'attentes utilisateur (résolution humaine explicite) et Inbox
.\trimtab.cmd wait list --project default --json
.\trimtab.cmd wait resolve --project default default-W-0001 --as-human --note "OK" --json
.\trimtab.cmd inbox add --project default --title "Idée annexe" --json

# Générer un fichier bootstrap AGENTS.md / CLAUDE.md
.\trimtab.cmd bootstrap --project default --target agents
```

## Développement, qualité et tests (100 % Docker)

Le service `trimtab-dev` (profil `dev`) conserve les caches Cargo en volumes (`cargo_registry`, `cargo_target`) :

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
