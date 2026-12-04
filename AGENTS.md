# Protocole d'exécution — Projet `trimtab` (piloté par Trimtab)

Ce projet est gouverné par le moteur déterministe **Trimtab**. Ne duplique pas les règles ici : demande systématiquement le paquet *Just-In-Time* correspondant à ta tâche active.

## Interfaces

- **MCP HTTP** : `http://127.0.0.1:7420/mcp` (`get_task_context`, `claim_task`, `record_evidence`, `transition_task`, `open_wait`, `capture_inbox`)
- **API HTTP** : `http://127.0.0.1:7420/v1/projects/trimtab/...` (contrat : `http://127.0.0.1:7420/openapi.json`)
- **CLI Windows (Docker)** : `.\trimtab.cmd task context --project trimtab <TASK_ID> --json`

## Boucle de travail obligatoire

1. Récupérer ou créer la tâche, puis la revendiquer (`claim_task` avec ta session et `expected_version`).
2. Charger le paquet *Just-In-Time* (`get_task_context`) à chaque changement d'étape et respecter strictement les `rules` et `gates_next` renvoyés.
3. Enregistrer des preuves vérifiées (`record_evidence`) avant chaque transition.
4. En cas de blocage nécessitant une décision, un secret ou une validation humaine, ouvrir une attente (`open_wait`) — seul un humain peut résoudre une attente bloquante.
5. Capturer toute demande annexe dans l'Inbox (`capture_inbox`) ou utiliser `push_urgent_task` en cas d'urgence réelle.
