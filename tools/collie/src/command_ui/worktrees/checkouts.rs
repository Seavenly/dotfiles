use std::path::Path;

use collie::{
    backend::Target,
    worktree::{Checkout, Repository},
};
use rune::{El, ScrollSpec, col, row, text};

use crate::{
    State,
    command_ui::repositories,
    theme,
    ui::{chrome_button, color, font, label},
};

fn checkout_row(target: &Target, root: &str, checkout: &Checkout, opening: bool) -> El {
    let folder = Path::new(&checkout.path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&checkout.path);
    let branch = checkout
        .branch
        .as_deref()
        .or_else(|| {
            checkout
                .revision
                .as_deref()
                .and_then(|revision| revision.get(..10))
        })
        .unwrap_or("Detached HEAD");
    let status = if checkout.bare {
        "Bare repository"
    } else if !checkout.available {
        "Unavailable"
    } else if checkout.locked {
        "Locked"
    } else {
        branch
    };
    let card = col()
        .key(format!("git-worktree/{}", checkout.path))
        .w_full()
        .gap(3.0)
        .padding(7.0)
        .radius(5.0)
        .fill(color(theme::CHROME))
        .child(
            row()
                .w_full()
                .gap(5.0)
                .child(
                    text(folder)
                        .grow(1.0)
                        .min_w(0.0)
                        .font(font(11.0, 600.0))
                        .color(color(theme::TEXT))
                        .truncate(),
                )
                .child(
                    text(status)
                        .min_w(0.0)
                        .font(font(10.0, 500.0))
                        .color(color(theme::MUTED))
                        .truncate(),
                ),
        )
        .child(
            text(&checkout.path)
                .font(font(10.0, 450.0).mono())
                .color(color(theme::MUTED))
                .wrap(),
        );
    if !checkout.available || opening {
        return card;
    }
    let target = target.clone();
    let root = root.to_owned();
    let path = checkout.path.clone();
    card.role("button")
        .label(format!("Open checkout {folder} · {status}"))
        .focusable(true)
        .hover(color(theme::SELECTED))
        .on_press_tx(crate::journal::press("checkout-open", move |s, tx| {
            repositories::open_checkout(s, &target, &root, &path, tx)
        }))
}

pub(super) fn view(s: &State, target: &Target, repo: &Repository, touch: bool) -> El {
    let view = &s.command.worktree;
    let expanded = view.listing_root() == Some(&repo.root);
    let root = repo.root.clone();
    let selected = target.clone();
    let toggle = chrome_button(
        "git-worktrees",
        if expanded {
            "Hide worktrees"
        } else {
            "Other worktrees…"
        },
        expanded,
        move |s, _| {
            if s.snapshot.selected.as_ref() == Some(&selected) {
                let view = &mut s.command.worktree;
                if view.listing_root() == Some(&root) {
                    view.checkout_root = None;
                } else {
                    view.checkout_root = Some(root.clone());
                    view.next = None;
                    if let Some(repo) = view
                        .value
                        .as_mut()
                        .and_then(|value| value.repository.as_mut())
                    {
                        repo.checkouts = None;
                        repo.checkout_error = None;
                    }
                }
            }
        },
    )
    .h(super::control_size(touch, 24.0))
    .px(5.0)
    .expanded(expanded);
    let heading = row().key("git-worktree-toggle-row").child(toggle);
    let mut panel = col().w_full().gap(5.0).child(heading);
    if !expanded {
        return panel;
    }
    if let Some(error) = &repo.checkout_error {
        return panel.child(label(error).key("git-worktree-error").wrap());
    }
    let Some(checkouts) = &repo.checkouts else {
        return panel.child(
            label(if view.pending || view.next.is_none() {
                "Reading worktrees…"
            } else {
                "Worktree listing unavailable"
            })
            .key("git-worktree-status")
            .wrap(),
        );
    };
    if checkouts.options.is_empty() {
        return panel.child(label("No other worktrees").key("git-no-worktrees"));
    }
    let opening = repositories::opening_workspace(s);
    if opening {
        panel = panel.child(label("Opening workspace…").key("git-worktree-opening"));
    }
    let mut list = col().w_full().gap(4.0);
    for checkout in &checkouts.options {
        list = list.child(checkout_row(target, &repo.root, checkout, opening));
    }
    if checkouts.limited {
        list = list.child(label("Showing the first 120 worktrees").wrap());
    }
    panel.child(
        col()
            .key("git-worktree-list")
            .w_full()
            .max_h(182.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(list),
    )
}
