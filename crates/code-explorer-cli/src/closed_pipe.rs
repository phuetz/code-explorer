//! Sortie silencieuse quand stdout est un tube fermé par le lecteur
//! (`code-explorer status | head -1`).
//!
//! Sous Unix, `main` rétablit SIGPIPE : le noyau termine le processus avant
//! toute erreur d'écriture. Windows n'a pas de SIGPIPE : l'écriture échoue avec
//! `ERROR_NO_DATA` (232, « The pipe is being closed ») ou `ERROR_BROKEN_PIPE`
//! (109), et `println!` panique. Plutôt que de remplacer les ~800 `println!`,
//! on traite le cas à la racine, sur toutes les plateformes :
//!
//! - un hook de panique reconnaît la panique de `println!`/`print!` sur un
//!   tube fermé et quitte sans message ;
//! - `main` fait de même pour une erreur `io::Error` remontée par un
//!   `write!`/`writeln!` suivi de `?`.
//!
//! Code de sortie : [`EXIT_CODE`] (0). Le lecteur a choisi de ne plus lire ; ce
//! n'est pas un échec du programme, et l'on n'émule pas le 141 d'un SIGPIPE
//! Unix, qui n'existe pas sous Windows.

use std::io;

/// Code de sortie quand la sortie standard est fermée.
pub const EXIT_CODE: i32 = 0;

/// `ERROR_BROKEN_PIPE` de Windows.
const WIN_ERROR_BROKEN_PIPE: i32 = 109;
/// `ERROR_NO_DATA` de Windows (« The pipe is being closed »).
const WIN_ERROR_NO_DATA: i32 = 232;

/// Vrai si le code d'erreur système désigne un tube fermé côté lecteur.
fn is_closed_pipe_code(code: i32) -> bool {
    matches!(code, WIN_ERROR_BROKEN_PIPE | WIN_ERROR_NO_DATA)
}

/// Classe une erreur d'E/S : `BrokenPipe` (EPIPE sous Unix) ou codes Windows
/// 109 et 232.
pub fn is_closed_pipe_error(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::BrokenPipe || err.raw_os_error().is_some_and(is_closed_pipe_code)
}

/// Vrai si une erreur `anyhow` a pour cause un tube fermé.
pub fn is_closed_pipe_anyhow(err: &anyhow::Error) -> bool {
    err.chain()
        .filter_map(|cause| cause.downcast_ref::<io::Error>())
        .any(is_closed_pipe_error)
}

/// Classe le message de la panique de `print!`/`println!`
/// (`failed printing to stdout: <erreur> (os error N)`). Le numéro suit
/// toujours le texte, quelle que soit la langue du système.
pub fn is_closed_pipe_panic_message(message: &str) -> bool {
    if !message.contains("failed printing to stdout") {
        return false;
    }
    message.contains("Broken pipe")
        || [WIN_ERROR_BROKEN_PIPE, WIN_ERROR_NO_DATA]
            .iter()
            .any(|code| message.contains(&format!("(os error {code})")))
        || message.contains("(os error 32)")
}

/// Installe le hook de panique : une panique d'impression sur tube fermé
/// termine le processus en silence, toute autre panique garde le hook par
/// défaut.
pub fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if is_closed_pipe_panic_message(&info.to_string()) {
            std::process::exit(EXIT_CODE);
        }
        default_hook(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_codes_232_and_109_are_closed_pipes() {
        assert!(is_closed_pipe_error(&io::Error::from_raw_os_error(232)));
        assert!(is_closed_pipe_error(&io::Error::from_raw_os_error(109)));
    }

    #[test]
    fn broken_pipe_kind_is_a_closed_pipe() {
        assert!(is_closed_pipe_error(&io::Error::from(
            io::ErrorKind::BrokenPipe
        )));
    }

    #[test]
    fn other_errors_are_not_closed_pipes() {
        assert!(!is_closed_pipe_error(&io::Error::from_raw_os_error(2)));
        assert!(!is_closed_pipe_error(&io::Error::from_raw_os_error(231)));
        assert!(!is_closed_pipe_error(&io::Error::from(
            io::ErrorKind::NotFound
        )));
    }

    #[test]
    fn closed_pipe_is_found_in_the_anyhow_chain() {
        let err = anyhow::Error::new(io::Error::from_raw_os_error(232)).context("écriture");
        assert!(is_closed_pipe_anyhow(&err));
        assert!(!is_closed_pipe_anyhow(&anyhow::anyhow!("autre échec")));
    }

    #[test]
    fn std_print_panic_messages_are_classified() {
        // Forme exacte du journal Windows de la PR #7, puis celle d'Unix.
        let windows = "panicked at library\\std\\src\\io\\stdio.rs:1168:9:\n\
                       failed printing to stdout: The pipe is being closed. (os error 232)";
        let windows_109 = "failed printing to stdout: The pipe has been ended. (os error 109)";
        let unix = "failed printing to stdout: Broken pipe (os error 32)";
        for message in [windows, windows_109, unix] {
            assert!(is_closed_pipe_panic_message(message), "{message}");
        }
        // Le texte d'une erreur construite par std lui-même, sans dépendre de la langue.
        let built = format!(
            "failed printing to stdout: {}",
            io::Error::from_raw_os_error(232)
        );
        assert!(is_closed_pipe_panic_message(&built), "{built}");
    }

    #[test]
    fn unrelated_panics_are_not_swallowed() {
        assert!(!is_closed_pipe_panic_message("index out of bounds"));
        assert!(!is_closed_pipe_panic_message(
            "failed printing to stdout: No space left on device (os error 28)"
        ));
        // Tube fermé sur stderr ou message sans rapport citant 232 : on ne masque pas.
        assert!(!is_closed_pipe_panic_message(
            "called `Result::unwrap()` on an `Err` value: (os error 232)"
        ));
    }
}
