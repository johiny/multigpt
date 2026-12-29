# MultiGPT — consulta de cuota por perfil desde CLI y MCP

Fecha: 2026-12-23 · Estado: aprobado para implementación local (sin commit/push todavía)

## Objetivo

Permitir que `multigpt-cli` y el servidor MCP (`multigpt-cli mcp`) consulten la
cuota vigente de Codex de **un perfil concreto** usando el mismo mecanismo que
la app de escritorio (Codex app-server → `account/rateLimits/read`).

## Contrato

### Núcleo (`multigpt_core::limits`)

- `spawn_codex(home)` — localiza el `codex.exe` más reciente en
  `%LOCALAPPDATA%\OpenAI\Codex\bin\*\codex.exe` y lo arranca como `app-server`
  con `CODEX_HOME=home`, sin `OPENAI_API_KEY`/`CODEX_API_KEY`/`OPENAI_BASE_URL`,
  `stdin/stdout` por tubería, `stderr` a null, `CREATE_NO_WINDOW` en Windows.
- `query(home) -> Result<Limits, LimitsError>` — handshake `initialize` →
  `initialized` → `account/rateLimits/read` con 15 s máx. y limpieza del proceso.
  - `Limits { plan: Option<String>, windows: Vec<Window> }`
  - `Window { used_percent: f64, window_duration_mins: Option<u64>, resets_at: Option<i64> }`,
    serializado en **camelCase** (`usedPercent`, `windowDurationMins`, `resetsAt`):
    contrato actual de la GUI (`read_limits`), no cambia.
  - Precedencia de bucket: `rateLimitsByLimitId.codex` → `rateLimits`.
    Rechaza `limitId` distinto de `codex`; ignora ventanas con `usedPercent < 0`;
    falla si no queda ninguna ventana.
  - `plan` desde `planType` del bucket (o `rateLimits.planType` como respaldo).
- `report(profile) -> Result<UsageReport, LimitsError>` — valida
  `auth_mode == chat_gpt_account`, `codex_home` absoluto y `auth.json` existente;
  consulta y devuelve:

```json
{
  "profile_id": "work",
  "name": "Work",
  "plan": "team",
  "checked_at": "2026-12-23T16:30:00Z",
  "windows": [
    {"window_duration_mins": 300, "used_percent": 3.0, "remaining_percent": 97.0,
     "resets_at": 1798049010, "resets_at_iso": "2026-12-23T18:03:30Z"},
    {"window_duration_mins": 10080, "used_percent": 60.0, "remaining_percent": 40.0,
     "resets_at": 1798322233, "resets_at_iso": "2026-12-26T21:57:13Z"}
  ]
}
```

  - `remaining_percent = clamp(100 - used_percent, 0, 100)`.
  - `checked_at` y `resets_at_iso` en RFC 3339 UTC (`Z`).
- Errores (`LimitsError`, `Display` en inglés): `MissingCli`, `MissingAuth`,
  `UnsupportedAccount`, `Unavailable`.

### CLI

`multigpt-cli usage <perfil> [--json]`

- Resuelve `<perfil>` igual que `open`/`close`: ID exacto o nombre completo
  único (sin distinguir mayúsculas); ambiguo/desconocido → error en español.
- Suelta el lock del workspace antes de consultar (la consulta puede tardar).
- Humano (hora local):

```
Perfil: Work (work)
Plan: team
Cuota 5 h: usado 3% · restante 97% · reinicia 2026-12-23 13:03
Cuota semanal: usado 60% · restante 40% · reinicia 2026-12-26 16:57
```

  Ventanas distintas: `Ventana <min> min`; sin duración: `Ventana`;
  sin `resets_at`: se omite «reinicia»; sin `plan`: se omite la línea `Plan`.
- `--json`: imprime exactamente el mismo JSON compacto que devuelve el MCP.
- Errores en español para `usage`: CLI ausente, perfil sin sesión ChatGPT,
  perfil sin cuota (API key), Codex sin respuesta.
- `--help` lista `usage <perfil> [--json]`.

### MCP (`multigpt-cli mcp [--profile ID]...`)

- Herramienta nueva `get_usage`, de solo lectura, listada **siempre** (como
  `list_profiles`), con esquema:
  `{"type":"object","properties":{"profile_id":{"type":"string","minLength":1}},"required":["profile_id"],"additionalProperties":false}`.
- Autorización: si se pasaron `--profile ID`, solo esos IDs responden; sin
  `--profile`, cualquier perfil existente (igual que `list_profiles` ve todos).
  Errores: `Profile not authorized`, `Unknown profile`, `Missing profile_id`,
  `Unexpected argument`, `Workspace unavailable`, y mensajes de cuota en inglés
  (`Codex CLI is not installed`, `Profile is not signed in with a ChatGPT account`,
  `Only ChatGPT-account profiles have Codex quota`, `Codex did not return usage data`).
- Respuesta: JSON de `UsageReport` (arriba) como texto del content; `isError`
  true en errores. Sin `--profile`, las herramientas de acción siguen ocultas:
  sin allowlist → 2 tools (`list_profiles`, `get_usage`); con allowlist → 5.
- No consume cuota ni envía mensajes; cierra el workspace antes de consultar.

### App de escritorio

- `app/src-tauri/src/limits.rs` delega en `multigpt_core::limits::query`;
  `read_limits` devuelve `Vec<Window>` con el mismo JSON camelCase que antes.
- `app/src-tauri/src/server.rs::spawn` delega en `spawn_codex`.

## Criterios de aceptación

1. `cargo test --workspace` verde (tests movidos a core + nuevos de reporte,
   camelCase, errores, tools/list 2/5, autorización MCP).
2. E2E CLI real: `usage "<nombre único>"` humano y `--json`; perfil inexistente y
   argumentos inválidos fallan sin abrir el workspace; cuota coincide con la
   consulta Python independiente (`account/rateLimits/read`).
3. E2E MCP real por stdio: `initialize` → `tools/list` (2 tools sin `--profile`,
   5 con `--profile`), `tools/call get_usage` devuelve JSON con
   `profile_id/name/plan/checked_at/windows`; perfil fuera de allowlist →
   `isError` con `Profile not authorized`; perfil desconocido → `Unknown profile`.
4. `cargo check --workspace` (app incluida) sin errores; fmt limpio.
5. README (sección CLI y MCP) y `docs/portable.txt` actualizados.

## Fuera de alcance

- Commit, push, release, bump de versión, reemplazo de binarios en Portable o
  instalados (requieren autorización aparte).
- Tocar la UI de la app o el formato JSON de `read_limits`.
