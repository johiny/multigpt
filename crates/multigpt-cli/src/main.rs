mod mcp;

use multigpt_core::limits::{self, LimitsError, UsageReport};
use multigpt_core::{discovery, process::ProcessIndex, CloseOutcome, Error, Profile, Result, Workspace};
use serde_json::json;
use std::{env, path::Path, process::ExitCode};

const HELP: &str = "MultiGPT CLI — gestor de perfiles para Windows

Uso: multigpt-cli <comando>

  list [--json]          Lista perfiles y estado sin mostrar credenciales
  usage <perfil> [--json] Consulta la cuota de Codex del perfil (ventanas 5 h y semanal)
  open <perfil>          Abre el perfil o activa su ventana (alias: switch)
  close <perfil> [--force]  Verifica el cierre. --force puede perder trabajo sin guardar
  create <nombre>        Crea un perfil ChatGPT sin abrirlo
  discover [carpeta]     Busca perfiles locales sin importarlos
  import <ruta>          Vincula un CODEX_HOME mostrado por discover
  mcp [--profile ID]...  MCP por stdio. Sin IDs solo lista perfiles
  --version              Muestra la versión
  --help                 Muestra esta ayuda

Usa el ID o el nombre completo. Escribe entre comillas los nombres y rutas con espacios.";

fn percent(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

fn usage_error(error: LimitsError) -> Error {
    let message = match error {
        LimitsError::MissingCli => {
            "No se encontró el Codex CLI instalado en %LOCALAPPDATA%\\OpenAI\\Codex\\bin (necesario para consultar la cuota)."
        }
        LimitsError::MissingAuth => {
            "El perfil no tiene una sesión de ChatGPT iniciada (falta auth.json en su CODEX_HOME)."
        }
        LimitsError::UnsupportedAccount => "Solo los perfiles con cuenta de ChatGPT tienen cuota de Codex.",
        LimitsError::Unavailable => {
            "Codex no devolvió la cuota del perfil. Comprueba el Codex CLI y la conexión."
        }
    };
    Error::msg(message)
}

fn print_usage(report: &UsageReport) {
    println!("Perfil: {} ({})", report.name, report.profile_id);
    if let Some(plan) = &report.plan {
        println!("Plan: {plan}");
    }
    for window in &report.windows {
        let label = match window.window_duration_mins {
            Some(300) => "Cuota 5 h".to_string(),
            Some(10080) => "Cuota semanal".to_string(),
            Some(mins) => format!("Ventana {mins} min"),
            None => "Ventana".to_string(),
        };
        let mut line = format!(
            "{label}: usado {}% · restante {}%",
            percent(window.used_percent),
            percent(window.remaining_percent)
        );
        if let Some(resets) = window.resets_at {
            if let Some(local) = chrono::DateTime::from_timestamp(resets, 0)
                .map(|when| when.with_timezone(&chrono::Local))
            {
                line.push_str(&format!(" · reinicia {}", local.format("%Y-%m-%d %H:%M")));
            }
        }
        println!("{line}");
    }
}

fn usage(selector: &str, as_json: bool) -> Result<()> {
    // Resolve the profile and release the workspace lock before querying Codex.
    let profile = {
        let workspace = Workspace::load()?;
        let id = resolve(&workspace.data.profiles, selector)?.to_owned();
        workspace.profile(&id).cloned().ok_or_else(|| Error::msg("Perfil no encontrado."))?
    };
    let report = limits::report(&profile).map_err(usage_error)?;
    if as_json {
        println!("{}", serde_json::to_string(&report)?);
    } else {
        print_usage(&report);
    }
    Ok(())
}


fn resolve<'a>(profiles: &'a [Profile], selector: &str) -> Result<&'a str> {
    if let Some(profile) = profiles.iter().find(|item| item.id == selector) {
        return Ok(&profile.id);
    }
    let name = selector.trim().to_lowercase();
    let mut matches = profiles.iter().filter(|item| item.name.to_lowercase() == name);
    match (matches.next(), matches.next()) {
        (Some(profile), None) => Ok(&profile.id),
        (None, _) => Err(Error::msg("Perfil no encontrado. Ejecuta multigpt-cli list.")),
        _ => Err(Error::msg("Hay varios perfiles con ese nombre. Usa el ID.")),
    }
}

fn list(as_json: bool) -> Result<()> {
    let profiles = Workspace::load()?.data.profiles;
    let index = ProcessIndex::scan();
    if as_json {
        let rows: Vec<_> = profiles.iter().map(|profile| json!({
            "id":profile.id, "name":profile.name, "group":profile.group,
            "running":!index.pids(&profile.user_data_dir).is_empty()
        })).collect();
        println!("{}", serde_json::to_string(&rows)?);
    } else if profiles.is_empty() {
        println!("Sin perfiles. Usa create o discover para empezar.");
    } else {
        println!("ESTADO\tID\tNOMBRE\tGRUPO");
        for profile in profiles {
            let status = if index.pids(&profile.user_data_dir).is_empty() { "Cerrado" } else { "Abierto" };
            println!("{status}\t{}\t{}\t{}", profile.id, profile.name, profile.group);
        }
    }
    Ok(())
}

fn discover(folder: &str) -> Result<()> {
    let profiles = Workspace::load()?.data.profiles;
    let found = discovery::discover(&profiles, folder)?;
    if found.is_empty() {
        println!("No se encontraron perfiles nuevos.");
    }
    for item in found {
        println!("{}\t{}", item.name, item.home);
    }
    Ok(())
}

fn run(args: &[&str]) -> Result<()> {
    match args {
        [] | ["--help" | "-h" | "help"] => println!("{HELP}"),
        ["--version" | "-V"] => println!("multigpt-cli {}", env!("CARGO_PKG_VERSION")),
        ["list"] => list(false)?,
        ["usage", selector] if !selector.trim().is_empty() => usage(selector, false)?,
        ["usage", selector, "--json"] if !selector.trim().is_empty() => usage(selector, true)?,
        ["mcp", options @ ..] => mcp::serve(options)?,
        ["list", "--json"] => list(true)?,
        ["discover"] => discover("")?,
        ["discover", folder] if !folder.trim().is_empty() => {
            let path = std::path::absolute(folder)?;
            discover(&path.to_string_lossy())?;
        }
        ["import", home] if !home.trim().is_empty() => {
            let id = Workspace::load()?.import_home(Path::new(home))?;
            println!("Perfil importado: {id}");
        }
        ["create", name] if !name.trim().is_empty() => {
            let input = serde_json::from_value(json!({
                "name":name, "auth_mode":"chat_gpt_account", "provider_kind":"official_chat_gpt"
            }))?;
            let profile = Workspace::load()?.save_profile(input)?;
            println!("Perfil creado: {}. Ábrelo con multigpt-cli open {}", profile.id, profile.id);
        }
        ["--open-profile", id] => Workspace::load()?.activate_profile(id, None)?,
        ["close", selector] | ["close", selector, "--force"] => {
            let workspace = Workspace::load()?;
            let id = resolve(&workspace.data.profiles, selector)?.to_owned();
            match workspace.close_profile(&id, args.len() == 3)? {
                CloseOutcome::AlreadyClosed => println!("El perfil ya estaba cerrado: {id}"),
                CloseOutcome::Closed => println!("Perfil cerrado: {id}"),
                CloseOutcome::Forced => println!("Cierre forzado: {id}"),
                CloseOutcome::StillRunning if args.len() == 3 => return Err(Error::msg("No se pudo confirmar el cierre forzado.")),
                CloseOutcome::StillRunning => return Err(Error::msg("El perfil sigue activo. Guarda el trabajo antes de reintentar con --force.")),
            }
        }
        ["open" | "switch", selector] => {
            let mut workspace = Workspace::load()?;
            let id = resolve(&workspace.data.profiles, selector)?.to_owned();
            workspace.activate_profile(&id, None)?;
            println!("Perfil activado: {id}");
        }
        _ => return Err(Error::msg("Argumentos incorrectos. Usa multigpt-cli --help.")),
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("MultiGPT: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(id: &str, name: &str) -> Profile {
        serde_json::from_value(json!({
            "id":id, "name":name, "auth_mode":"chat_gpt_account",
            "provider":multigpt_core::ProviderConfig::default_chatgpt(),
            "codex_home":"demo", "user_data_dir":"demo", "created_at":"", "updated_at":""
        })).unwrap()
    }

    #[test]
    fn exact_ids_win_and_ambiguous_names_are_rejected() {
        let profiles = [profile("one","Trabajo"), profile("two","TRABAJO"), profile("three","Área personal")];
        assert_eq!(resolve(&profiles, "two").unwrap(), "two");
        assert_eq!(resolve(&profiles, "área personal").unwrap(), "three");
        assert!(resolve(&profiles, "trabajo").is_err());
        assert!(resolve(&profiles, "per").is_err());
    }

    #[test]
    fn invalid_commands_do_not_open_a_workspace() {
        assert!(run(&["close"]).is_err());
        assert!(run(&["import", ""]).is_err());
        assert!(run(&["create", " "]).is_err());
        assert!(run(&["open", "one", "two"]).is_err());
        assert!(run(&["list", "--unknown"]).is_err());
        assert!(run(&["usage"]).is_err());
        assert!(run(&["usage", " "]).is_err());
        assert!(run(&["usage", "work", "--unknown"]).is_err());
    }

    #[test]
    fn help_lists_usage_command_and_errors_are_specific() {
        assert!(HELP.contains("usage <perfil> [--json]"));
        assert_eq!(
            usage_error(LimitsError::MissingAuth).to_string(),
            "El perfil no tiene una sesión de ChatGPT iniciada (falta auth.json en su CODEX_HOME)."
        );
        assert_eq!(percent(97.0), "97");
        assert_eq!(percent(97.5), "97.5");
    }
}
