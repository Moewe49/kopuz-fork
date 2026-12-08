//! Hands the Settings "Profiles" section (`pages::settings_profiles`) the app's
//! profile flows. `pages` cannot depend on this crate, so the section gets
//! callbacks through a context instead.

use crate::profile_switch::ProfileSwitchCtx;
use dioxus::prelude::*;
use pages::settings_profiles::ProfileManagement;

/// Provide [`ProfileManagement`] built from `ctx`; call once from `App`.
pub fn provide_profile_management(ctx: ProfileSwitchCtx) {
    provide_context(ProfileManagement {
        store: ctx.profile_store,
        switching: ctx.switching,
        switch: Callback::new(move |id: String| ctx.begin_switch(id)),
        add_account: Callback::new(move |()| ctx.open_add_account()),
        create_local: Callback::new(move |name: String| {
            ctx.create_local_profile(&name)
                .map(|_| ())
                .map_err(|e| i18n::t_with("profile_action_failed", &[("error", e.to_string())]))
        }),
    });
}
