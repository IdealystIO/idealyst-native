use idea_ui::{Stack, Tab, Tabs, Typography};
use idea_ui_layout::{AppFrame, SidebarItem, SidebarState, SidebarToggle};
use runtime_core::{Reactive, Signal};

#[component]
fn RouteFrame(
    #[prop(required)] tabs: Signal<Vec<Tab>>,
    active: Reactive<String>,
    #[prop(required)] navigate: Rc<dyn Fn(&str)>,
    #[prop(static)] swap: bool,
    #[prop(static)] sidebar_title: Option<String>,
    children: Vec<Element>,
) -> Element {
    let sidebar = SidebarState::default();
    let select = navigate.clone();
    let current = active.clone();
    let menu = ui! {
        Stack() {
            if let Some(title) = sidebar_title {
                if !sidebar.is_drawer() {
                    Typography(content = title.clone())
                }
            }
            for tab in (if !sidebar.is_drawer() || sidebar.drawer.get() { tabs.get() } else { Vec::new() }), key = tab.id.clone() {
                SidebarItem(
                    sidebar = sidebar,
                    label = tab.label.get(),
                    active = {
                        let current = current.clone();
                        let id = tab.id.clone();
                        rx!(current.get() == id)
                    },
                    on_press = {
                        let go = select.clone();
                        let id = tab.id.clone();
                        Rc::new(move || go(&id)) as Rc<dyn Fn()>
                    },
                )
            }
        }
    };
    ui! {
        AppFrame(state = sidebar, sidebar = vec![menu]) {
            if sidebar.is_drawer() && swap {
                    Tabs(tabs = tabs, active = active.clone(), on_change = {
                        let go = navigate.clone();
                        Rc::new(move |id: String| go(&id)) as Rc<dyn Fn(String)>
                    })
            }
            if sidebar.is_drawer() && !swap {
                SidebarToggle(sidebar = sidebar)
            }
            children
        }
    }
}
