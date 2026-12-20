mod mcp;

use multigpt_core::{discovery, process::ProcessIndex, CloseOutcome, Error, Profile, Result, Workspace};
use serde_json::json;
use std::{env, path::Path, process::ExitCode};

const HELP: &str = "MultiGPT CLI — gestor de perfiles para Windows

Uso: multigpt-cli <comando>

  list [--json]          Lista perfiles y estado sin mostrar credenciales
  open <perfil>          Abre el perfil o activa su ventana (alias: switch)
  close <perfil> [--force]  Verifica el cierre. --force puede perder trabajo sin guardar
  create <nombre>        Crea un perfil ChatGPT sin abrirlo
  discover [carpeta]     Busca perfiles locales sin importarlos
  import <ruta>          Vincula un CODEX_HOME mostrado por discover
  mcp [--profile ID]...  MCP por stdio. Sin IDs solo lista perfiles
  --version              Muestra la versión
  --help                 Muestra esta ayuda

Usa el ID o el nombre completo. Escribe entre comillas los nombres y rutas con espacios.";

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
    }
}
