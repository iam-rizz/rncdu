use rncdu::app::look;
use rncdu::ui::theme::{Theme, ThemeName};

fn env<'a>(vars: &'a [(&str, &str)]) -> impl Fn(&str) -> Option<String> + 'a {
    |name| {
        vars.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| (*value).to_owned())
    }
}

#[test]
fn colors_depend_on_the_terminal() {
    let theme = |vars: &[(&str, &str)]| look(ThemeName::Light, false, env(vars)).theme;
    assert_eq!(theme(&[]), Theme::new(ThemeName::Light, false));
    for value in ["truecolor", "24bit"] {
        assert_eq!(
            theme(&[("COLORTERM", value)]),
            Theme::new(ThemeName::Light, true)
        );
    }
    let both = [("COLORTERM", "truecolor"), ("NO_COLOR", "1")];
    assert_eq!(theme(&both), Theme::new(ThemeName::Mono, true));
    let empty = [("COLORTERM", "truecolor"), ("NO_COLOR", "")];
    assert_eq!(theme(&empty), Theme::new(ThemeName::Light, true));
}

#[test]
#[cfg(unix)]
fn ascii_depends_on_the_locale() {
    for (vars, ascii) in [
        (&[("LANG", "en_US.UTF-8")][..], false),
        (&[("LANG", "en_US.utf8")], false),
        (&[("LANG", "C")], true),
        (&[], true),
        (&[("LC_ALL", "C"), ("LANG", "en_US.UTF-8")], true),
        (
            &[("LC_ALL", ""), ("LC_CTYPE", "C.UTF-8"), ("LANG", "C")],
            false,
        ),
    ] {
        let look = look(ThemeName::Dark, false, env(vars));
        assert_eq!((look.ascii, look.ascii_names), (ascii, ascii), "{vars:?}");
    }
    // The option changes lines and bars, not the names of files.
    let look = look(ThemeName::Dark, true, env(&[("LANG", "C.UTF-8")]));
    assert_eq!((look.ascii, look.ascii_names), (true, false));
}
