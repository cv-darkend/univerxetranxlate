use univerxetranxlate_core::request::Requests;

#[test]
fn only_the_newest_request_may_show_its_answer() {
    let mut requests = Requests::default();
    let old = requests.begin();
    assert!(requests.is_current(old));

    let new = requests.begin();
    assert_ne!(old, new);
    assert!(!requests.is_current(old));
    assert!(requests.is_current(new));
}

#[test]
fn closing_the_popup_leaves_no_request_waiting() {
    let mut requests = Requests::default();
    let closed = requests.begin();
    requests.cancel();
    assert!(!requests.is_current(closed));

    let reopened = requests.begin();
    assert!(!requests.is_current(closed));
    assert!(requests.is_current(reopened));
}

#[test]
fn an_identity_travels_to_another_thread() {
    let mut requests = Requests::default();
    let id = requests.begin();
    let returned = std::thread::spawn(move || id).join().unwrap();
    assert!(requests.is_current(returned));
}
