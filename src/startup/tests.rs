use super::*;

const EXE: &str = r"C:\Users\Zoë\AppData\Local\ChronoLog\chronolog.exe";

fn state(command: &str, approved: Option<&[u8]>) -> Startup {
    classify(Some(command), approved, Path::new(EXE))
}

#[test]
fn only_the_minimized_flag_starts_hidden() {
    let parse = |arguments: &[&str]| is_minimized(arguments.iter().map(OsString::from));
    assert!(!parse(&[]));
    assert!(parse(&["--minimized"]));
    assert!(parse(&["--other", "--MINIMIZED"]));
    assert!(!parse(&["minimized", "--minimized=no"]));
}

#[test]
fn the_written_command_is_recognised_as_this_copy() {
    let command = run_command(Path::new(EXE));
    assert_eq!(command, format!("\"{EXE}\" --minimized"));
    assert_eq!(state(&command, None), Startup::On);
}

#[test]
fn the_program_is_found_with_or_without_quotes() {
    assert_eq!(program_of(r#""C:\My Apps\a.exe" --x"#), r"C:\My Apps\a.exe");
    assert_eq!(program_of(r" C:\My Apps\A.EXE --x"), r"C:\My Apps\A.EXE");
    assert_eq!(program_of("a.exe"), "a.exe");
    assert_eq!(program_of("something else"), "something else");
    assert_eq!(program_of("\""), "");
}

#[test]
fn paths_are_compared_the_way_windows_does() {
    assert!(same_path(r"C:\A\Zoë.exe", r"c:/a/ZOË.EXE"));
    assert!(same_path(r"\\?\C:\a.exe", r"C:\a.exe"));
    assert!(!same_path(r"C:\a\b.exe", r"C:\b.exe"));
}

#[test]
fn an_entry_for_another_copy_is_reported_with_its_path() {
    let other = r"C:\src\target\release\chronolog.exe";
    assert_eq!(
        state(&format!("\"{other}\" --minimized"), None),
        Startup::OtherCopy(other.to_owned())
    );
}

#[test]
fn turning_the_entry_off_in_task_manager_is_respected() {
    let command = run_command(Path::new(EXE));
    assert_eq!(
        state(&command, Some(&[3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8])),
        Startup::TurnedOffInWindows
    );
    assert_eq!(state(&command, Some(&[2, 0, 0, 0])), Startup::On);
    assert_eq!(state(&command, Some(&[])), Startup::On);
    // Without an entry there is nothing to turn off.
    assert_eq!(classify(None, Some(&[3]), Path::new(EXE)), Startup::Off);
}

#[test]
fn registry_text_ends_at_the_first_zero() {
    let data: Vec<u8> = "Zoë\0x".encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert_eq!(decode_text(&data), "Zoë");
    assert_eq!(decode_text(&[]), "");
}
