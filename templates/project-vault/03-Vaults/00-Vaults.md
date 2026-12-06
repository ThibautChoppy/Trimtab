---
type: vaults
projet: "{{PROJECT_NAME}}"
project_id: "{{PROJECT_ID}}"
---
# Vaults Obsidian connectés — {{PROJECT_NAME}}

Trimtab supporte plusieurs vaults Obsidian par projet via le champ `vaults:` de `pack/pack.yaml`.

## Sécurité et confinement

- Tous les chemins absolus sont strictement confinés sous `TRIMTAB_VAULT_ROOT` (par défaut `/vault` dans Docker).
- Les dossiers `90-Archives/`, `99-Pieces-jointes/`, `.obsidian/`, `.trash/` et `.git/` sont exclus de l'indexation et du listing.
- Les agents IA lisent les notes via les outils MCP `vault_list` et `vault_read` (lecture sûre anti-path-traversal) et recherchent par sens via `memory_search`.

## Vaults déclarés

| ID | Nom | Chemin (conteneur / relatif) | Rôle |
|---|---|---|---|
| `principal` | Vault Projet {{PROJECT_NAME}} | `/vault` | `docs` |
