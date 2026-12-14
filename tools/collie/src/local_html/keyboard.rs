use rune::Mods;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum EscapeDestination {
    History,
    Overview,
    Workspace,
}

pub(super) fn escape_destination(
    history_first: bool,
    can_go_back: bool,
    showing_subpage: bool,
) -> EscapeDestination {
    match (history_first, can_go_back, showing_subpage) {
        (true, true, _) => EscapeDestination::History,
        (true, false, true) => EscapeDestination::Overview,
        _ => EscapeDestination::Workspace,
    }
}

pub(super) fn primary(mods: Mods, macos: bool) -> bool {
    mods.primary()
        && !mods.alt
        && if macos {
            !mods.ctrl
        } else {
            mods.ctrl && !mods.logo
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_back_returns_through_report_pages_before_leaving() {
        use EscapeDestination::*;

        assert_eq!(escape_destination(true, true, true), History);
        assert_eq!(escape_destination(true, true, false), History);
        assert_eq!(escape_destination(true, false, true), Overview);
        assert_eq!(escape_destination(true, false, false), Workspace);
        assert_eq!(escape_destination(false, true, true), Workspace);
    }

    #[test]
    fn android_control_is_the_browser_primary_modifier() {
        let control = Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        };
        assert!(primary(control, false));
        assert!(primary(
            Mods {
                shift: true,
                ..control
            },
            false
        ));
        assert!(!primary(
            Mods {
                alt: true,
                ..control
            },
            false
        ));
        assert!(!primary(
            Mods {
                logo: true,
                ..control
            },
            false
        ));
        assert!(!primary(control, true));
    }

    #[test]
    fn macos_command_remains_the_browser_primary_modifier() {
        let command = Mods {
            cmd: true,
            logo: true,
            ..Mods::default()
        };
        assert!(primary(command, true));
        assert!(!primary(
            Mods {
                ctrl: true,
                ..command
            },
            true
        ));
        assert!(!primary(
            Mods {
                alt: true,
                ..command
            },
            true
        ));
    }
}
