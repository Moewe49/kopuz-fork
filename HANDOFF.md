# HANDOFF – perf/qwen-orchestrator-run (Lauf 5)

Status: 2026-12-05, Budget GRUEN. Ziel des Users: lokales Qwen-Setup (OpenCode-Orchestrator, worker-pc/fw) an
diesem Fork testen und verbessern; nebenbei Fork schneller/kuerzer machen. Claude nur Uebersicht + Zusammenfuehrung.
Build: cmake der VS Build Tools auf PATH (siehe Lauf 4). Abnahme immer pro Crate, nie die ganze Workspace-Suite noetig.

## Setup-Aenderungen (lokal, nicht im Repo)
- ~/.config/opencode/agents/orchestrator.md: Regel 4 auf 1 Slot je Rechner (max 1 worker-pc + 1 worker-fw parallel).
- worker-pc/fw.md: Testbefehl sprachneutral (Rust `cargo test -p`), Bash-Timeout 600000. Backup: agents.bak-20261205b.

## Pakete
| ID | Ziel | Dateien | Abnahme | Status | Worker |
|----|------|---------|---------|--------|--------|
| S1 | Kandidaten pages+components | – (nur lesen) | Liste datei:zeile | in Arbeit (Qwen PC, plan) | qwen-pc |
| S2 | Kandidaten server+reader+hooks+utils | – (nur lesen) | Liste datei:zeile | in Arbeit (Qwen FW, plan) | qwen-fw |

## Messungen Orchestrator
| Lauf | Aufgabe | Worker | Dauer | Ergebnis |
|------|---------|--------|-------|----------|

## Naechste Schritte fuer Qwen
(wird bei Abbruch gefuellt)
