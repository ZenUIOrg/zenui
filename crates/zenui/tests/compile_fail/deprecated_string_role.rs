#![allow(unused_braces)]

use zenui::prelude::*;

fn main() {
    let role = signal(String::from("dialog"));
    let _ = view! { <view role={role} /> };
}
