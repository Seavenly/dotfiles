use rune::Mods;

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
