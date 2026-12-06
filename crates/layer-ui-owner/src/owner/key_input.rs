use super::fixture::OwnerFixture;
use layer_ui::CommandId;

fn held(keysym: u32, utf8: &str) -> OwnerFixture {
    let mut owner = OwnerFixture::new([1200, 800]);
    owner.turn();
    owner.key(keysym, utf8, true);
    owner.turn();
    owner
}

#[test]
fn k2_a_held_space_pans_until_its_real_release() {
    let mut owner = held(0x20, " ");
    assert_eq!(owner.session().navigation_mode(), Some(layer_ui::NavigationMode::Pan), "Space keeps panning while held");
    owner.key(0x20, " ", false);
    owner.turn();
    assert_eq!(owner.session().navigation_mode(), None);
}

#[test]
fn k3_holding_alt_samples_colour_until_alt_is_released() {
    let mut owner = held(0xffe9, "");
    assert!(owner.session().command(CommandId::Eyedropper).selected, "Alt holds the eyedropper");
    owner.key(0xffe9, "", false);
    owner.turn();
    assert!(!owner.session().command(CommandId::Eyedropper).selected);
}

#[test]
fn k2_window_focus_loss_ends_held_keys() {
    let mut owner = held(0x20, " ");
    owner.send(super::OwnerMsg::Blur);
    owner.turn();
    assert_eq!(owner.session().navigation_mode(), None, "focus loss releases the held Space");
}
