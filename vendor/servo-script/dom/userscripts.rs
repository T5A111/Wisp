/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use embedder_traits::AllowOrDeny;
use script_bindings::inheritance::Castable;
use script_bindings::root::DomRoot;

use crate::dom::bindings::codegen::Bindings::PermissionStatusBinding::PermissionName;
use crate::dom::globalscope::GlobalScope;
use crate::dom::html::htmlheadelement::HTMLHeadElement;
use crate::dom::node::NodeTraits;
use crate::dom::permissions::record_permission_request_result;
use crate::dom::window::Window;
use crate::realms::enter_auto_realm;

/// Wisp: The name of the entry that has, instead of a script, the origins that may show
/// notifications. Pages expect to find an earlier permission without asking.
const GRANTED: &str = "wisp-notifications";

pub(crate) fn load_script(head: &HTMLHeadElement) {
    let doc = head.owner_document();
    // Wisp: A document of DOMParser or createHTMLDocument shares the window of its creator.
    // The scripts would run in that page again for each such document.
    if !doc.has_browsing_context() {
        return;
    }
    let mut userscripts = doc.window().userscripts().to_owned();
    userscripts.retain(|entry| {
        if entry.source_file().is_none_or(|name| name.as_os_str() != GRANTED) {
            return true;
        }
        let global = doc.window().upcast::<GlobalScope>();
        let origin = global.origin().immutable().ascii_serialization().into_owned();
        if doc.window().is_top_level() &&
            entry.script().split(' ').any(|granted| granted == origin)
        {
            record_permission_request_result(
                PermissionName::Notifications,
                global,
                AllowOrDeny::Allow,
            );
        }
        false
    });
    if userscripts.is_empty() {
        return;
    }
    let win = DomRoot::from_ref(doc.window());
    doc.add_delayed_task(task!(UserScriptExecute: |cx, win: DomRoot<Window>| {
        let global_scope = win.as_global_scope();
        let mut realm = enter_auto_realm(cx, global_scope);
        let cx = &mut realm.current_realm();

        for user_script in userscripts {
            _ = global_scope.evaluate_js_on_global(
                cx,
                user_script.script().into(),
                &user_script.source_file().map(|path| path.to_string_lossy().to_string()).unwrap_or_default(),
                None,
                None,
            );
        }
    }));
}
