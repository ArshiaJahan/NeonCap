// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if std::env::args().any(|a| a == "--selftest") {
        neoncap_lib::selftest();
        return;
    }
    neoncap_lib::run()
}
