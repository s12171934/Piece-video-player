//! module-contract.md "등록 정보와 검증" 1~6 항을 검사한다.

use module_api::{
    ActionId, Binding, Command, HostEffect, ModuleDescriptor, ModuleId, Payload, PayloadKind,
    Shortcut, SurfaceId, SurfaceKind, Trigger,
};
use std::{any::TypeId, collections::HashSet};

/// 선언이 계약 규칙을 모두 만족하면 `Ok`, 아니면 위반 사유 목록을 돌려준다.
pub fn validate_descriptor(d: &ModuleDescriptor) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();

    // 1. 식별자
    if d.id.0.trim().is_empty() {
        errors.push("빈 모듈 ID".to_string());
    } else if !is_slug(d.id.0) {
        errors.push(format!(
            "모듈 ID `{}` 는 소문자·숫자·하이픈 슬러그가 아님",
            d.id.0
        ));
    }
    if d.title.trim().is_empty() {
        errors.push("빈 표시명".to_string());
    }
    let mut action_ids = HashSet::new();
    for a in &d.actions {
        if a.id.0.is_empty() {
            errors.push("빈 명령 ID".to_string());
        }
        if !action_ids.insert(a.id.0) {
            errors.push(format!("중복 명령 ID `{}`", a.id.0));
        }
    }
    let mut surface_ids = HashSet::new();
    for s in &d.surfaces {
        if s.id.0.is_empty() {
            errors.push("빈 표면 ID".to_string());
        }
        if !surface_ids.insert(s.id.0) {
            errors.push(format!("중복 표면 ID `{}`", s.id.0));
        }
    }

    // 2. 참조 — views 와 창 단축키는 선언한 표면만 가리킨다.
    let surface_exists = |id: &SurfaceId| d.surfaces.iter().any(|s| s.id == *id);
    for a in &d.actions {
        for v in &a.views {
            if !surface_exists(v) {
                errors.push(format!(
                    "명령 `{}` 의 views 가 없는 표면 `{}` 를 가리킴",
                    a.id.0, v.0
                ));
            }
        }
        // 3. 뷰는 Invoke 만 쓴다.
        if !a.views.is_empty() && !matches!(a.trigger, Trigger::Invoke) {
            errors.push(format!("뷰 명령 `{}` 은 Invoke 여야 함", a.id.0));
        }
        if let PayloadKind::Choice(options) = a.input
            && options.is_empty()
        {
            errors.push(format!("명령 `{}` 의 Choice 후보가 비어 있음", a.id.0));
        }
        if matches!(a.trigger, Trigger::PressRelease) && !matches!(a.input, PayloadKind::Empty) {
            errors.push(format!(
                "PressRelease 명령 `{}` 은 인자가 없어야 함",
                a.id.0
            ));
        }
    }
    let mut shortcuts = HashSet::new();
    for b in &d.bindings {
        let (command, shortcut, window_surface, global) = match b {
            Binding::Menu(c) | Binding::Toolbar(c) => (c, None, None, false),
            Binding::Window(s, k, c) => (c, Some(k), Some(s), false),
            Binding::Global(k, c) => (c, Some(k), None, true),
        };
        if let Some(s) = window_surface
            && !surface_exists(s)
        {
            errors.push(format!("창 단축키가 없는 표면 `{}` 를 가리킴", s.0));
        }
        match d.actions.iter().find(|a| a.id == command.action) {
            None => errors.push(format!("연결이 없는 명령 `{}` 을 가리킴", command.action.0)),
            Some(a) => {
                if !global && !matches!(a.trigger, Trigger::Invoke) {
                    errors.push(format!("메뉴·툴바·창 연결 `{}` 은 Invoke 여야 함", a.id.0));
                }
                if let Err(e) = check_payload(&a.input, &command.payload) {
                    errors.push(format!("연결 `{}` 의 고정 인자: {e}", a.id.0));
                }
            }
        }
        // 4. 조합
        if let Some(k) = shortcut {
            match normalize_shortcut(k) {
                Err(e) => errors.push(e),
                Ok(key) => {
                    if !shortcuts.insert(key.clone()) {
                        errors.push(format!("중복 기본 연결 `{key}`"));
                    }
                }
            }
        }
    }

    // 5. 사이드바
    if let Some(menu) = &d.menu_entry {
        match d.surfaces.iter().find(|s| s.id == menu.surface) {
            None => errors.push(format!(
                "menu_entry 가 없는 표면 `{}` 를 가리킴",
                menu.surface.0
            )),
            Some(s) if matches!(s.kind, SurfaceKind::Panel) => {
                errors.push(format!("menu_entry 가 Panel 표면 `{}` 을 가리킴", s.id.0))
            }
            Some(_) => {}
        }
    }

    // 6. 설정 행
    let mut keys = HashSet::new();
    for s in &d.settings {
        if let Err(e) = crate::settings::validate_setting_key(s.key) {
            errors.push(e);
        }
        if s.title.trim().is_empty() {
            errors.push(format!("설정 `{}` 의 표시명이 비어 있음", s.key));
        }
        if !keys.insert(s.key) {
            errors.push(format!("중복 설정 키 `{}`", s.key));
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// 전달 때 모든 인자를 검사하는 규칙(3항)을 셸이 쓰도록 공개한다.
pub fn check_payload(kind: &PayloadKind, payload: &Payload) -> Result<(), String> {
    match (kind, payload) {
        (PayloadKind::Empty, Payload::Empty) | (PayloadKind::Text, Payload::Text(_)) => Ok(()),
        (PayloadKind::Choice(options), Payload::Choice(v)) if options.contains(v) => Ok(()),
        (PayloadKind::Choice(_), Payload::Choice(v)) => Err(format!("선언하지 않은 후보 `{v}`")),
        _ => Err("인자 형식이 선언과 다름".to_string()),
    }
}

/// 뷰에서 온 명령을 셸이 검사하는 규칙(명령 전달 2·3항): 선언한 명령이고, 발신 표면이 `views`
/// 에 있고, `Invoke` 이며 인자가 맞아야 한다.
pub fn check_view_command(
    d: &ModuleDescriptor,
    surface: SurfaceId,
    command: &Command,
) -> Result<(), String> {
    let action = find_action(d, command.action)
        .ok_or_else(|| format!("선언하지 않은 명령 `{}`", command.action.0))?;
    if !action.views.contains(&surface) {
        return Err(format!(
            "표면 `{}` 은 명령 `{}` 을 보낼 수 없음",
            surface.0, action.id.0
        ));
    }
    if !matches!(action.trigger, Trigger::Invoke) {
        return Err(format!("뷰 명령 `{}` 은 Invoke 여야 함", action.id.0));
    }
    check_payload(&action.input, &command.payload)
}

/// 셸이 표시 키 `(ModuleId, SurfaceId)` 에 짝지은 뷰 팩터리 하나의 선언. AppKit 타입 없이
/// 등록 검증(계약 "등록 정보와 검증" 2항, 디자인 "조립과 등록")을 하려고 값만 뽑은 것이다.
/// (계약의 `SurfaceKind` 가 `Clone` 이 아니라 이 타입도 복사하지 않는다.)
pub struct ViewFactorySpec {
    pub module: ModuleId,
    pub surface: SurfaceId,
    pub kind: SurfaceKind,
    pub state_type: TypeId,
}

/// 표면마다 종류와 상태 타입이 맞는 뷰 팩터리가 정확히 하나 있어야 한다. 선언하지 않은 표면이나
/// 다른 모듈을 가리키는 팩터리, 중복 팩터리는 오류다.
pub fn check_view_factories(
    d: &ModuleDescriptor,
    factories: &[ViewFactorySpec],
) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    for f in factories {
        if f.module != d.id {
            errors.push(format!(
                "뷰 팩터리 `{}/{}` 가 다른 모듈을 가리킴",
                f.module.0, f.surface.0
            ));
        } else if !d.surfaces.iter().any(|s| s.id == f.surface) {
            errors.push(format!("뷰 팩터리가 없는 표면 `{}` 을 가리킴", f.surface.0));
        }
    }
    for s in &d.surfaces {
        let mine: Vec<_> = factories
            .iter()
            .filter(|f| f.module == d.id && f.surface == s.id)
            .collect();
        match mine.as_slice() {
            [] => errors.push(format!("표면 `{}` 의 뷰 팩터리가 없음", s.id.0)),
            [f] => {
                if !same_kind(&f.kind, &s.kind) {
                    errors.push(format!("표면 `{}` 과 뷰 팩터리의 종류가 다름", s.id.0));
                }
                if f.state_type != s.state_type {
                    errors.push(format!("표면 `{}` 과 뷰 팩터리의 상태 타입이 다름", s.id.0));
                }
            }
            _ => errors.push(format!("표면 `{}` 의 뷰 팩터리가 둘 이상", s.id.0)),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// 모듈이 돌려준 효과 하나를 셸 코어처럼 검사한다(계약 "화면 갱신"): 자기 모듈이 선언한 표면만
/// 가리키고, `Hide` 는 자기 보조 패널(`Panel`)만 닫는다. 권한·모달·포커스의 사용자 근거 확인은
/// `shell-app` 몫이라 여기서 하지 않는다.
pub fn check_effect(d: &ModuleDescriptor, effect: &HostEffect) -> Result<(), String> {
    let surface = |id: &SurfaceId| {
        d.surfaces
            .iter()
            .find(|s| s.id == *id)
            .ok_or_else(|| format!("선언하지 않은 표면 `{}`", id.0))
    };
    match effect {
        HostEffect::Invalidate(s) | HostEffect::Show(s, _) => surface(s).map(|_| ()),
        HostEffect::Hide(s) => match surface(s)?.kind {
            SurfaceKind::Panel => Ok(()),
            SurfaceKind::Content => Err(format!("`Hide` 는 패널만 닫음: `{}`", s.0)),
        },
        HostEffect::Confirm(..)
        | HostEffect::RequestPermission(..)
        | HostEffect::Availability(..) => Ok(()),
    }
}

fn same_kind(a: &SurfaceKind, b: &SurfaceKind) -> bool {
    matches!(
        (a, b),
        (SurfaceKind::Content, SurfaceKind::Content) | (SurfaceKind::Panel, SurfaceKind::Panel)
    )
}

fn find_action(d: &ModuleDescriptor, id: ActionId) -> Option<&module_api::ActionSpec> {
    d.actions.iter().find(|a| a.id == id)
}

fn is_slug(s: &str) -> bool {
    !s.starts_with('-')
        && !s.ends_with('-')
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn normalize_shortcut(k: &Shortcut) -> Result<String, String> {
    use module_api::Modifier;
    let key = k.key.trim().to_lowercase();
    let known = key.chars().count() == 1 && key.chars().all(|c| c.is_ascii_alphanumeric())
        || matches!(
            key.as_str(),
            "space" | "return" | "tab" | "escape" | "delete" | "left" | "right" | "up" | "down"
        );
    if !known {
        return Err(format!("알 수 없는 키 `{}`", k.key));
    }
    let mut mods = [false; 4];
    for m in &k.modifiers {
        let i = match m {
            Modifier::Control => 0,
            Modifier::Option => 1,
            Modifier::Command => 2,
            Modifier::Shift => 3,
        };
        if mods[i] {
            return Err(format!("`{}` 조합에 중복 보조키", k.key));
        }
        mods[i] = true;
    }
    if !(mods[0] || mods[1] || mods[2]) {
        return Err(format!(
            "`{}` 단축키에 Control·Option·Command 가 없음",
            k.key
        ));
    }
    let names = ["ctrl", "opt", "cmd", "shift"];
    let prefix: Vec<&str> = (0..4).filter(|i| mods[*i]).map(|i| names[i]).collect();
    Ok(format!("{}+{key}", prefix.join("+")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use module_api::*;
    use std::any::TypeId;

    fn base() -> ModuleDescriptor {
        ModuleDescriptor {
            id: ModuleId("sample"),
            title: "샘플",
            menu_entry: Some(ModuleMenuSpec {
                surface: SurfaceId("main"),
            }),
            settings: vec![SettingSpec {
                key: "flag",
                title: "플래그",
                kind: SettingKind::Toggle { default: true },
            }],
            actions: vec![ActionSpec {
                id: ActionId("go"),
                title: "이동",
                trigger: Trigger::Invoke,
                input: PayloadKind::Empty,
                needs: vec![],
                views: vec![SurfaceId("main")],
            }],
            bindings: vec![Binding::Menu(Command {
                action: ActionId("go"),
                payload: Payload::Empty,
            })],
            surfaces: vec![SurfaceSpec {
                id: SurfaceId("main"),
                title: "본문",
                kind: SurfaceKind::Content,
                state_type: TypeId::of::<()>(),
            }],
        }
    }

    #[test]
    fn valid_descriptor_passes() {
        assert!(validate_descriptor(&base()).is_ok());
    }

    #[test]
    fn rejects_each_rule_violation() {
        let mut d = base();
        d.id = ModuleId("");
        assert!(validate_descriptor(&d).is_err());

        let mut d = base();
        d.settings.push(SettingSpec {
            key: "flag",
            title: "중복",
            kind: SettingKind::Toggle { default: false },
        });
        assert!(validate_descriptor(&d).is_err());

        for bad in ["", "a/b", ".", ".."] {
            let mut d = base();
            d.settings[0].key = bad;
            assert!(validate_descriptor(&d).is_err(), "{bad}");
        }

        let mut d = base();
        d.bindings = vec![Binding::Menu(Command {
            action: ActionId("missing"),
            payload: Payload::Empty,
        })];
        assert!(validate_descriptor(&d).is_err());

        let mut d = base();
        d.surfaces[0].kind = SurfaceKind::Panel;
        assert!(validate_descriptor(&d).is_err());

        let mut d = base();
        d.actions[0].views = vec![SurfaceId("nope")];
        assert!(validate_descriptor(&d).is_err());

        let mut d = base();
        d.bindings = vec![Binding::Window(
            SurfaceId("main"),
            Shortcut {
                key: "1",
                modifiers: vec![],
            },
            Command {
                action: ActionId("go"),
                payload: Payload::Empty,
            },
        )];
        assert!(validate_descriptor(&d).is_err());

        let mut d = base();
        d.bindings = vec![Binding::Menu(Command {
            action: ActionId("go"),
            payload: Payload::Text("x".into()),
        })];
        assert!(validate_descriptor(&d).is_err());
    }

    #[test]
    fn view_factories_must_pair_exactly_once() {
        let d = base();
        let spec = |surface: &'static str, kind: SurfaceKind, state_type: TypeId| ViewFactorySpec {
            module: ModuleId("sample"),
            surface: SurfaceId(surface),
            kind,
            state_type,
        };
        let good = || spec("main", SurfaceKind::Content, TypeId::of::<()>());
        assert!(check_view_factories(&d, &[good()]).is_ok());
        assert!(check_view_factories(&d, &[]).is_err(), "누락");
        assert!(check_view_factories(&d, &[good(), good()]).is_err(), "중복");
        let wrong_kind = spec("main", SurfaceKind::Panel, TypeId::of::<()>());
        assert!(check_view_factories(&d, &[wrong_kind]).is_err());
        let wrong_type = spec("main", SurfaceKind::Content, TypeId::of::<u8>());
        assert!(check_view_factories(&d, &[wrong_type]).is_err());
        let stray = spec("other", SurfaceKind::Content, TypeId::of::<()>());
        assert!(check_view_factories(&d, &[good(), stray]).is_err());
    }

    #[test]
    fn effects_must_target_own_surfaces() {
        let d = base();
        assert!(check_effect(&d, &HostEffect::Invalidate(SurfaceId("main"))).is_ok());
        assert!(check_effect(&d, &HostEffect::Invalidate(SurfaceId("x"))).is_err());
        assert!(
            check_effect(
                &d,
                &HostEffect::Show(SurfaceId("x"), DisplayPolicy::KeepFocus)
            )
            .is_err()
        );
        assert!(check_effect(&d, &HostEffect::Hide(SurfaceId("main"))).is_err());
    }

    #[test]
    fn view_command_must_come_from_declared_surface() {
        let d = base();
        let cmd = Command {
            action: ActionId("go"),
            payload: Payload::Empty,
        };
        assert!(check_view_command(&d, SurfaceId("main"), &cmd).is_ok());
        assert!(check_view_command(&d, SurfaceId("other"), &cmd).is_err());
        let bad = Command {
            action: ActionId("go"),
            payload: Payload::Text(String::new()),
        };
        assert!(check_view_command(&d, SurfaceId("main"), &bad).is_err());
    }
}
