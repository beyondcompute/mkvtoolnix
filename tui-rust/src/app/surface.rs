/// Key binding entry for a modal surface table.
#[derive(Debug, Clone, Copy)]
pub struct SurfaceBinding<Action> {
    pub code: crossterm::event::KeyCode,
    pub modifiers: crossterm::event::KeyModifiers,
    pub action: Action,
    pub hint: Option<&'static str>,
}

pub(super) const fn surface_key<Action>(
    code: crossterm::event::KeyCode,
    modifiers: crossterm::event::KeyModifiers,
    action: Action,
) -> SurfaceBinding<Action> {
    SurfaceBinding {
        code,
        modifiers,
        action,
        hint: None,
    }
}

pub(crate) const fn surface_plain<Action>(
    code: crossterm::event::KeyCode,
    action: Action,
    hint: Option<&'static str>,
) -> SurfaceBinding<Action> {
    SurfaceBinding {
        code,
        modifiers: crossterm::event::KeyModifiers::NONE,
        action,
        hint,
    }
}

pub(super) const fn surface_ctrl<Action>(
    character: char,
    action: Action,
    hint: Option<&'static str>,
) -> SurfaceBinding<Action> {
    SurfaceBinding {
        code: crossterm::event::KeyCode::Char(character),
        modifiers: crossterm::event::KeyModifiers::CONTROL,
        action,
        hint,
    }
}

pub(crate) fn find_surface_action<Action: Copy>(
    table: &[SurfaceBinding<Action>],
    code: crossterm::event::KeyCode,
    modifiers: crossterm::event::KeyModifiers,
    mut available: impl FnMut(Action) -> bool,
) -> Option<Action> {
    table
        .iter()
        .find(|binding| {
            crate::keys::matches_binding(binding.code, binding.modifiers, code, modifiers)
                && available(binding.action)
        })
        .map(|binding| binding.action)
}

pub(crate) fn surface_keys_row<Action: Copy>(
    table: &[SurfaceBinding<Action>],
    mut label_for: impl FnMut(Action) -> Option<&'static str>,
) -> String {
    table
        .iter()
        .filter_map(|binding| {
            let keys = binding.hint?;
            let label = label_for(binding.action)?;
            Some(format!("{keys} {label}"))
        })
        .collect::<Vec<_>>()
        .join("  ")
}
