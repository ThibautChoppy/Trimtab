# Consignes des agents — Dépôt Trimtab

La connaissance humaine durable du projet (Vision, PLD, Architecture, Décisions `D001+`, Opérations, Journal) vit dans le vault Obsidian `Trimtab Obsidian`. Ce fichier fixe les règles d'exécution permanentes applicables à chaque intervention sur le code.

## 1. Discipline « matériel contraint » (sobriété embarquée — D015)

Concevoir, écrire et optimiser chaque module comme si Trimtab devait fonctionner en continu sur un matériel à ressources très limitées (CPU modeste, faible RAM, disque contraint) :

- **Mémoire & allocations** : privilégier les emprunts (`&str`, `&[T]`), le traitement en flux/itérateurs et les structures compactes ; proscrire les `.clone()` superflus et le chargement intégral de gros fichiers ou tables SQLite en mémoire.
- **Base de données** : requêtes SQLite en mode WAL, indexées, préparées et bornées (`LIMIT`) ; `project_id` obligatoire sur toutes les tables métier (D011).
- **Dépendances & binaire** : n'ajouter une crate qu'en cas de besoin réel (préférer l'open source éprouvé avec le minimum de features activées) ; conserver `onnx-embed` hors image Docker par défaut (D014) ; garder `[profile.release]` optimisé (`lto`, `strip`, `panic = "abort"`).
- **Disque & Git** : accès Git 100 % éphémère (`fetch -> travail -> clean` garanti via `EphemeralWorkspace` / `Drop`, zéro bind-mount local — D012).

## 2. Norme de code Rust stricte (D015)

- `unsafe_code = "forbid"` et `warnings = "deny"` dans `Cargo.toml`.
- Interdiction stricte en code de production (hors `#[cfg(test)]`) de `unwrap()`, `expect()`, `panic!()`, `todo!()`, `unimplemented!()`, `dbg!()` et des découpages/indexations susceptibles de paniquer (`&s[..n]` → utiliser `.get(..n)`).
- Erreurs typées et explicites via `thiserror` ; aucun secret dans les logs ni dans les messages d'erreur.
- Respect de `rustfmt.toml` et `clippy.toml` sans `#[allow(...)]` injustifié.
- Workflow 100 % Docker Desktop (D009) — exécuter avant chaque commit :
  ```powershell
  docker compose --profile dev run --rm trimtab-dev bash -c "cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test"
  ```

## 3. Livraison Git progressive & synchronisation du vault (D015)

- **Commits & push progressifs** : commiter en français par lot ou sous-lot atomique dès que la vérification (`fmt`, `clippy`, `test`) est verte, puis `git push` progressivement vers `origin` (jamais de `force-push`, vérification préalable de `git status` / absence de secret).
- **Mise à jour systématique du vault** : après chaque livraison, changement d'architecture, de procédure d'exploitation ou décision validée par Thibaut, mettre à jour immédiatement les notes correspondantes du vault (`04-Decisions/Registre.md`, `06-Journal/Journal.md`, `02-Produit-PLD/00-PLD.md`, `03-Architecture/00-Architecture.md`, `05-Operations/00-Operations.md`).
- **Sécurité & irréversible** : aucun secret dans Git ou le vault (support `*_FILE` obligatoire — D010) ; aucune suppression ni action irréversible sans validation explicite de Thibaut.
- **Évolution protocole** : dès la fin du Lot 2, ce fichier sera remplacé par le bootstrap minimal généré par `trimtab`.
