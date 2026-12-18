//! # Collection screen: loading, error, empty and no-results states
//!
//! summary: A resource-backed list screen whose loading, error-with-retry, first-run empty and no-results states all come from idea-ui-layout's ListStates, in the screen's own words.
//! tags: states, loading, empty, error, retry, no results, resource, search, list, ListStates
//! render: / @phone => Customers, Northwind, Contoso, !No customers yet
//! render: / @desktop => Customers, Northwind, Enterprise, Contoso
//! render: /empty @phone => No customers yet, Add customer, !Northwind
//! render: /error @desktop => Couldn't load customers, Try again, !Northwind
//!
//! A screen that shows data has five states, and each is designed — not
//! left to whatever an empty `Vec` happens to render:
//!
//! | State | Show | Never |
//! | --- | --- | --- |
//! | loading | a table's header row with one spinner under it (`loading_mode = ListLoading::Spinner`), or a placeholder where a list's rows go | a blank page, or a spinner over the whole screen |
//! | error | what failed and a retry, where the rows go | a toast (it vanishes before it's read) |
//! | empty (first run) | what this is for + the action that fills it | "No data" |
//! | no results (filtered) | which search matched nothing + how to clear it | the first-run empty state |
//! | data | the list | — |
//!
//! `idea_ui_layout::ListStates` draws the first four: the screen hands it
//! the load's phase and its words, and never draws a state itself. Every
//! line takes a signal or `rx!`, so it can quote the search, and the
//! buttons say what the screen says ("Try again", "Clear search").
//!
//! The page header, actions and search field stay put across every state —
//! only the region below them changes — so nothing jumps when data lands.
//!
//! The `/empty` and `/error` routes exist only so this demo can show those
//! states; in an app the one screen moves between them on its own. (The
//! loading state is what shows until the fetch settles in a live client;
//! a server render waits for the fetch, so it never paints it.)
//!
//! Depends on the `page_layout` recipe (`crate::page_layout`).

use crate::page_layout::{Page, PageWidth};
use idea_ui::{typography_kind, Button, Field, List, ListItem, Typography};
use idea_ui_layout::{Action, Blank, ListPhase, ListStates};
use runtime_core::{resource, rx, signal, ui, Element, Ref, Route, Screen, Signal};
use std::rc::Rc;
use swap_navigator::{SwapBuilder, SwapHandle, SwapNavigator};

#[derive(Clone, PartialEq)]
struct Customer {
    name: &'static str,
    plan: &'static str,
}

/// Which backend the demo pretends to talk to.
#[derive(Clone, Copy, PartialEq)]
enum Backend {
    Customers,
    Empty,
    Failing,
}

const ALL: &[Customer] = &[
    Customer { name: "Northwind", plan: "Enterprise" },
    Customer { name: "Contoso", plan: "Team" },
    Customer { name: "Fabrikam", plan: "Starter" },
];

/// Stand-in for a network call.
async fn fetch_customers(backend: Backend, query: String) -> Result<Vec<Customer>, String> {
    match backend {
        Backend::Customers => Ok(ALL
            .iter()
            .filter(|c| c.name.to_lowercase().contains(&query.to_lowercase()))
            .cloned()
            .collect()),
        Backend::Empty => Ok(Vec::new()),
        Backend::Failing => Err("The server didn't respond.".into()),
    }
}

pub fn app() -> Element {
    idea_ui::install_idea_theme(idea_ui::light_theme());
    const HOME: Route<()> = Route::<()>::new("customers", "/");
    const EMPTY: Route<()> = Route::<()>::new("empty", "/empty");
    const ERROR: Route<()> = Route::<()>::new("error", "/error");
    let nav: Ref<SwapHandle> = Ref::new();
    let builder = SwapNavigator::new(&HOME)
        .screen(HOME, |_| Screen::new(ui! { CustomersScreen(backend = Backend::Customers) }))
        .screen(EMPTY, |_| Screen::new(ui! { CustomersScreen(backend = Backend::Empty) }))
        .screen(ERROR, |_| Screen::new(ui! { CustomersScreen(backend = Backend::Failing) }));
    ui! { builder.bind(nav) }
}

#[runtime_core::component]
fn CustomersScreen(#[prop(static, default = Backend::Customers)] backend: Backend) -> Element {
    let query: Signal<String> = signal(String::new());
    // Refetches whenever `query` changes; the resource drops the superseded fetch,
    // which aborts its request.
    let customers = resource(query, move |q, _cancel| fetch_customers(backend, q));

    let on_query: Rc<dyn Fn(String)> = Rc::new(move |v| query.set(v));
    let add: Rc<dyn Fn()> = Rc::new(|| {});
    let retry: Rc<dyn Fn()> = Rc::new(move || customers.refetch());
    let clear: Rc<dyn Fn()> = Rc::new(move || query.set(String::new()));

    ui! {
        Page(
            title = "Customers",
            width = PageWidth::Narrow,
            actions = Some(ui! { Button(label = "Add customer", on_click = add.clone()) }),
        ) {
            // A search field is the one field with no visible label — its
            // placeholder and position say what it is — but it still names
            // itself for screen readers.
            Field(
                value = query,
                on_change = on_query,
                placeholder = Some("Search customers".to_string()),
                accessibility_label = Some("Search customers".to_string()),
            )
            ListStates(
                phase = rx!(ListPhase::of(customers.loading(), customers.error())),
                is_empty = rx!(customers.data().is_none_or(|rows| rows.is_empty())),
                // What tells first run from no results: a search is on.
                narrowed = rx!(!query.get().is_empty()),
                blank = Blank::new("No customers yet")
                    .body("Customers you add show up here, with their plan and usage.")
                    .action(Action::new("Add customer", add.clone())),
                no_match = rx!(format!("No customers match “{}”.", query.get())),
                no_match_action = Some(Action::new("Clear search", clear.clone())),
                failed_title = "Couldn't load customers".to_string(),
                on_retry = Some(retry.clone()),
                retry_label = "Try again".to_string(),
                rows = move || ui! {
                    List {
                        for c in customers.data().unwrap_or_default(), key = c.name {
                            ListItem(label = c.name.to_string(), trailing = Some(ui! {
                                Typography(content = c.plan, muted = true, kind = typography_kind::BodySm)
                            }))
                        }
                    }
                },
            )
        }
    }
}
