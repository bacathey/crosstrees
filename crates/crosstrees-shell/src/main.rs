//! Entry point for the Crosstrees desktop shell.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    crosstrees_shell::run()
}
