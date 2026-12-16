//! Shared login accounts. The default UI is one flat set; imported and
//! optional advanced groups stay compatible. Password entry is Windows-owned.
use super::*;
use crate::remote::{Account, Binding, Book};
use std::collections::BTreeMap;

#[derive(Clone)]
pub(super) enum CatalogEdit {
    Book(Option<Book>),
    RemoveBook(Book),
    Account(Option<Book>, Option<Account>),
    RemoveAccount(Account),
}

#[derive(Default)]
pub(super) struct Picker {
    pub account: Option<Account>,
    pub missing: Option<Binding>,
    pub confirmed: bool,
}

impl Picker {
    pub fn new(profile: &Profile, snapshot: &Snapshot) -> Self {
        let account = snapshot.accounts.iter().find(|a| Some(a.binding) == profile.binding).cloned();
        let missing = if account.is_none() { profile.binding } else { None };
        Self { account, missing, confirmed: false }
    }

    pub fn choice(&self) -> Result<Option<Account>> {
        ensure!(self.missing.is_none(), "原保存账号不存在。请选一个现有账号，或明确选择 Windows 提示登录。");
        Ok(self.account.clone())
    }
}

fn labels(snapshot: &Snapshot) -> Vec<String> {
    let mut occurrences = BTreeMap::new();
    for entry in &snapshot.accounts {
        *occurrences.entry(entry.name.to_lowercase()).or_insert(0usize) += 1;
    }
    let books: BTreeMap<_, _> = snapshot.books.iter().map(|b| (b.id, b.name.as_str())).collect();
    snapshot.accounts.iter().map(|entry| {
        let mut label = format!("{} · {}", entry.name, entry.username);
        if occurrences.get(&entry.name.to_lowercase()).copied().unwrap_or(0) > 1 {
            label.push_str(" · ");
            label.push_str(books.get(&entry.binding.vault).copied().unwrap_or("分组不可用"));
        }
        label
    }).collect()
}

impl Home {
    pub(super) fn confirm_catalog(&mut self, edit: CatalogEdit, win: &Window, cx: &mut Ctx<'_>) -> Result<()> {
        let form = self.form.as_ref().context("未打开表单")?;
        match edit {
            CatalogEdit::Book(old) => {
                let name = form.text(0, cx);
                self.run(cx, move |d| {
                    d.change_vault(|v| v.save_book(old.as_ref(), name))?;
                    Ok("账号分组已保存".into())
                });
            }
            CatalogEdit::RemoveBook(book) => self.run(cx, move |d| {
                d.change_vault(|v| v.remove_book(&book))?;
                Ok("空分组已移除".into())
            }),
            CatalogEdit::RemoveAccount(account) => self.run(cx, move |d| {
                d.change_vault(|v| v.remove_account(&account))?;
                Ok("账号已移除。Windows 自身的会话凭据未改动。".into())
            }),
            CatalogEdit::Account(book, old) => {
                let name = form.text(0, cx);
                let user = form.text(1, cx);
                let owner = native(win) as usize;
                let rotate = old.as_ref().is_none_or(|a| a.username != user) || form.checked(0);
                self.run(cx, move |d| {
                    d.check_account_edit(book.as_ref(), old.as_ref(), &name, &user)?;
                    let protected = if rotate {
                        let Some(blob) = crate::remote::native::prompt_for_account(owner, &name, &user)?
                            else { return Ok("已取消，原有账号未更改".into()); };
                        Some(blob)
                    } else { None };
                    d.change_vault(|v| match book.as_ref() {
                        Some(book) => v.save_account(book, old.as_ref(), name, user, protected),
                        None => v.save_default_account(name, user, protected.context("新增账号需要密码")?),
                    })?;
                    Ok("账号已保存。选择此账号的连接在下次登录时使用最新密码。".into())
                });
            }
        }
        Ok(())
    }

    fn account_form(&mut self, book: Option<Book>, old: Option<Account>, win: &mut Window, cx: &mut Ctx<'_>) {
        let title = match &old {
            Some(account) => format!("编辑保存的账号 · {} 个连接在用。密码只更新这一次。", self.vault.references(account.binding)),
            None => "新增保存的账号 · 确定后在 Windows 安全窗口输入密码".into(),
        };
        let mut form = Form::new(&title, Editor::Catalog(CatalogEdit::Account(book, old.clone())))
            .field(cx, "显示名称", old.as_ref().map_or("", |a| a.name.as_str()))
            .field(cx, "登录用户名", old.as_ref().map_or("", |a| a.username.as_str()));
        if old.is_some() { form = form.flag("更新密码（改用户名时必填）", false); }
        self.present(form, win, cx);
    }

    pub(super) fn picker_view(&self, form: &Form, cx: &Ctx<'_>) -> gpui::Div {
        let picker = &form.picker;
        let legacy = matches!(&form.mode, Editor::Profile(Some(p)) if p.binding.is_none() && self.vault.bound.contains(&p.connection_id));
        let manual = picker.account.is_none() && picker.missing.is_none();
        let heading = if legacy { "不选共享账号（保留旧单连接密码）" } else { "Windows 提示登录（默认）" };
        let mut out = section("登录账号").child(strip()
            .child(button(cx, "login-manually", heading, manual, |s,_,_| {
                if let Some(f) = s.form.as_mut().filter(|_| !s.busy) { f.picker = Picker::default(); }
            })))
            .child(tag(if picker.missing.is_some() {
                "原保存账号已失效，请重新选一项，或者选择 Windows 提示登录。"
            } else if picker.account.is_some() {
                "已选保存账号。手动用户名可留空，若填写则必须与所选账号一致。更改主机或端口需重新点选账号。"
            } else {
                "也可直接选用下方保存的账号，无须选 Vault 或分组。"
            }));
        let names = labels(&self.vault);
        let n = names.len();
        if n == 0 {
            out = out.child(tag("暂无保存账号。从远程会话页进入「管理保存的账号」即可新增。"));
        } else {
            out = out.child(tag("保存的账号"))
                .child(uniform_list("saved-account-choices", n, cx.processor(move |s, rows: std::ops::Range<usize>, _, c| {
                    let Some(f) = &s.form else { return Vec::new(); };
                    rows.filter_map(|i| {
                        let account = s.vault.accounts.get(i)?;
                        let label = names.get(i)?.clone();
                        let selected = f.picker.account.as_ref() == Some(account);
                        let choice = account.clone();
                        Some(div().w_full().h(px(38.)).flex().items_center()
                            .child(button(c, format!("select-entry-{i}"), label, selected, move |s,_,_| {
                                if let Some(f) = s.form.as_mut().filter(|_| !s.busy) {
                                    f.picker = Picker { account: Some(choice.clone()), missing: None, confirmed: true };
                                }
                            })))
                    }).collect::<Vec<_>>()
                })).w_full().h(px(38. * n.min(5) as f32)).flex_none());
        }
        out
    }

    pub(super) fn catalog_view(&self, cx: &Ctx<'_>) -> gpui::Div {
        let mut content = section("保存的账号").child(strip()
            .child(button(cx, "new-default-entry", "＋ 新增账号", true, |s,w,c| s.account_form(None, None, w, c))))
            .child(tag("一个账号可被多条远程连接复用。密码通过 Windows 输入，只改一次，不复制到每条连接。"));
        let names = labels(&self.vault);
        let n = names.len();
        if n == 0 {
            content = content.child(tag("还没有保存账号。先新增，再在任意连接的「登录账号」中选择。"));
        } else {
            content = content.child(uniform_list("saved-accounts", n, cx.processor(move |s, rows: std::ops::Range<usize>, _, c| {
                rows.filter_map(|i| {
                    let account = s.vault.accounts.get(i)?.clone();
                    let book = s.vault.books.iter().find(|b| b.id == account.binding.vault)?.clone();
                    let delete = account.clone();
                    let count = s.vault.references(account.binding);
                    Some(div().h(px(42.)).w_full().flex().items_center().gap_2()
                        .child(div().min_w_0().flex_1().overflow_hidden()
                            .child(format!("{} · {count} 个连接", names.get(i)?)))
                        .child(button(c, format!("edit-entry-{i}"), "编辑 / 更新密码", false, move |s,w,c|
                            s.account_form(Some(book.clone()), Some(account.clone()), w, c)))
                        .child(button(c, format!("delete-entry-{i}"), "移除", false, move |s,w,c| {
                            if count > 0 {
                                s.feedback(format!("仍有 {count} 个连接在用，请先改绑或改为手动登录。"), c);
                            } else {
                                s.present(Form::new(&format!("移除账号「{}」？", delete.name),
                                    Editor::Catalog(CatalogEdit::RemoveAccount(delete.clone()))), w, c);
                            }
                        })))
                }).collect::<Vec<_>>()
            })).w_full().h(px(42. * n.min(8) as f32)).flex_none());
        }
        content = content.child(button(cx, "advanced-account-groups", if self.account_groups { "收起高级分组" } else { "高级分组 · 可选" },
            false, |s,_,_| s.account_groups = !s.account_groups));
        if self.account_groups {
            let mut groups = section("高级分组（可选）").child(button(cx, "new-vault", "＋ 新建分组", false, |s,w,c| {
                s.present(Form::new("账号分组", Editor::Catalog(CatalogEdit::Book(None))).field(c, "分组名称", ""), w, c)
            }));
            for (i, book) in self.vault.books.iter().enumerate().filter(|(_,b)| !b.standard()) {
                let create = book.clone();
                let rename = book.clone();
                let remove = book.clone();
                groups = groups.child(strip().child(tag(book.name.clone()))
                    .child(button(cx, format!("new-entry-{i}"), "在此分组新增账号", false, move |s,w,c|
                        s.account_form(Some(create.clone()), None, w, c)))
                    .child(button(cx, format!("rename-book-{i}"), "改名", false, move |s,w,c|
                        s.present(Form::new("修改分组名称", Editor::Catalog(CatalogEdit::Book(Some(rename.clone()))))
                            .field(c, "分组名称", &rename.name), w, c)))
                    .child(button(cx, format!("remove-book-{i}"), "移除空分组", false, move |s,w,c|
                        s.present(Form::new(&format!("移除空分组「{}」？不会级联移除账号。", remove.name),
                            Editor::Catalog(CatalogEdit::RemoveBook(remove.clone()))), w, c))));
            }
            content = content.child(groups);
        }
        content
    }
}
