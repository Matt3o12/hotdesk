//! What `hotdesk --version` shows, and whether that is old.

use std::{env, fs, path::Path};

use hotdesk_system::Systems;

use crate::{date::Date, settings};

/// Set by the package. A build from files that are not committed has no date, and nobody knows how old it is.
const DATE: &str = "HOTDESK_DATE";

/// From then on, `hotdesk doctor` warns.
pub const OLD: i64 = 30;

/// From then on, each session says it as well.
pub const VERY_OLD: i64 = 60;

/// When this version of hotdesk was made, if that is known
pub fn date() -> Option<Date> {
    Date::parse(&env::var(DATE).ok()?)
}

/// What to do about an old version, if it is at least this many days old
pub fn too_old(days: i64) -> Option<String> {
    let date = date().filter(|date| date.age() >= days)?;
    Some(format!(
        "this hotdesk is from {date}. A newer one has security updates for the kernel of the VMs and more. If it comes \
         from a flake, 'nix flake update hotdesk' gets it"
    ))
}

/// Everything behind the name. Does not read the configuration, and leaves out what it cannot find.
pub fn text() -> String {
    let version = env!("CARGO_PKG_VERSION");
    let hotdesk = date().map_or_else(|| version.to_owned(), |date| format!("{version} ({date})"));
    match system() {
        Some(system) => format!("{hotdesk}\nsystem of the VMs: {system}"),
        None => hotdesk,
    }
}

fn system() -> Option<String> {
    let (image, is_own) = settings::image().ok()?;
    if is_own {
        return Some(image.display().to_string());
    }
    let date = image_date(&image)?;
    let cache = hotdesk_places::cache(&settings::home().ok()?).ok()?;
    let checked = Systems::new(&cache, &image).ok()?.state().ok()?.checked;
    Some(match checked {
        Some(checked) => format!("{date}, security updates from {}", Date::of(checked)),
        None => date.to_string(),
    })
}

/// The day of the packages in the image
fn image_date(image: &Path) -> Option<Date> {
    Date::parse(&fs::read_to_string(image.join("date")).ok()?)
}
