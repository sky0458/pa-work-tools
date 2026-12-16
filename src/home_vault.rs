//! Vault GPUI projection. All text fields edit labels and usernames only.
//! Password input happens in a system-owned, masked, non-persisting dialog.
use super::*;
use crate::remote::{Account, Book};

#[derive(Clone)]
pub(super) enum CatalogEdit {
    Book(Option<Book>),
    RemoveBook(Book),
    Account(Book, Option<Account>),
    RemoveAccount(Account),
}

#[derive(Default)]
pub(super) struct Picker {
    pub book: Option<uuid::Uuid>,
    pub account: Option<Account>,
    pub confirmed: bool,
}

impl Picker {
    pub fn new(profile: &Profile, snapshot: &Snapshot) -> Self {
        let reference = profile.binding;
        Self {
            book: reference.map(|b| b.vault),
            account: snapshot.accounts.iter().find(|a| Some(a.binding) == reference).cloned(),
            confirmed: false,
        }
    }

    pub fn choice(&self) -> Result<Option<Account>> {
        ensure!(self.book == self.account.as_ref().map(|a| a.binding.vault),
            "请在所选 Vault 中选择一项凭据，或选择不使用自定义 Vault");
        Ok(self.account.clone())
    }
}

impl Home {
    pub(super) fn confirm_catalog(&mut self, edit: CatalogEdit, win: &Window, cx: &mut Ctx<'_>) -> Result<()> {
        let form = self.form.as_ref().context("未打开表单")?;
        match edit {
            CatalogEdit::Book(old) => {
                let name = form.text(0, cx);
                self.run(cx, move |d| {
                    d.change_vault(|v| v.save_book(old.as_ref(), name))?;
                    Ok("Vault 已保存".into())
                });
            }
            CatalogEdit::RemoveBook(book) => self.run(cx, move |d| {
                d.change_vault(|v| v.remove_book(&book))?;
                Ok("空 Vault 已移除".into())
            }),
            CatalogEdit::RemoveAccount(account) => self.run(cx, move |d| {
                d.change_vault(|v| v.remove_account(&account))?;
                Ok("凭据已移除。Windows 自身的会话凭据未改动。".into())
            }),
            CatalogEdit::Account(book, old) => {
                let name = form.text(0, cx);
                let user = form.text(1, cx);
                let owner = native(win) as usize;
                let rotate = old.as_ref().is_none_or(|a| a.username != user) || form.checked(0);
                self.run(cx, move |d| {
                    // Preflight and commit use fresh reads; never hold an I/O
                    // lock across an interactive Windows dialog.
                    d.check_account_edit(&book, old.as_ref(), &name, &user)?;
                    let protected = if rotate {
                        let title = format!("{} / {}", book.name, name);
                        let Some(blob) = crate::remote::native::prompt_for_account(owner, &title, &user)?
                            else { return Ok("已取消，原有凭据未更改".into()); };
                        Some(blob)
                    } else { None };
                    d.change_vault(|v| v.save_account(&book, old.as_ref(), name, user, protected))?;
                    Ok("凭据已保存。只在明确使用 Vault 连接时交给 Windows。".into())
                });
            }
        }
        Ok(())
    }

    fn account_form(&mut self, book: Book, old: Option<Account>, win: &mut Window, cx: &mut Ctx<'_>) {
        let title = match &old {
            Some(account) => format!("编辑凭据 · {} · {} 个连接在用。更新密码对这些连接一并生效。更换账号请先改绑。", book.name, self.vault.references(account.binding)),
            None => format!("新增凭据 · {} · 确定后在 Windows 安全窗口输入密码", book.name),
        };
        let mut form = Form::new(&title, Editor::Catalog(CatalogEdit::Account(book, old.clone())))
            .field(cx, "凭据名称", old.as_ref().map_or("", |a| a.name.as_str()))
            .field(cx, "登录用户名", old.as_ref().map_or("", |a| a.username.as_str()));
        if old.is_some() {
            form = form.flag("更新密码（改用户名时必填）", false);
        }
        self.present(form, win, cx);
    }

    pub(super) fn picker_view(&self, form: &Form, cx: &Ctx<'_>) -> gpui::Div {
        let picker = &form.picker;
        let mut books = strip().child(tag("凭据来源"))
            .child(button(cx, "no-custom-vault", "不使用自定义 Vault", picker.book.is_none(), |s,_,_| {
                if let Some(f) = s.form.as_mut().filter(|_| !s.busy) { f.picker = Picker::default(); }
            }));
        for (i, book) in self.vault.books.iter().enumerate() {
            let id = book.id;
            books = books.child(button(cx, format!("select-book-{i}"), book.name.clone(), picker.book == Some(id), move |s,_,_| {
                if let Some(f) = s.form.as_mut().filter(|_| !s.busy) {
                    if f.picker.book != Some(id) {
                        f.picker = Picker { book: Some(id), ..Default::default() };
                    }
                }
            }));
        }
        let mut section = div().w_full().flex().flex_col().gap_2().child(books);
        if let Some(id) = picker.book {
            let mut entries = strip();
            let mut count = 0;
            for (i, a) in self.vault.accounts.iter().enumerate().filter(|(_,a)| a.binding.vault == id) {
                let selected = picker.account.as_ref() == Some(a);
                let choice = a.clone();
                count += 1;
                entries = entries.child(button(cx, format!("select-entry-{i}"),
                    format!("{} · {}", a.name, a.username), selected, move |s,_,_| {
                        if let Some(f) = s.form.as_mut().filter(|_| !s.busy) {
                            f.picker.account = Some(choice.clone());
                            f.picker.confirmed = true;
                        }
                    }));
            }
            section = section.child(entries).child(tag(if count == 0 {
                "此 Vault 不存在或尚无凭据，请先在 Vault 管理中添加，或解除引用。"
            } else {
                "选择凭据后用户名可留空，填写则必须完全一致。更改目标请重新点选凭据。"
            }));
        } else {
            section = section.child(tag("不使用共享凭据。已有单连接密码仍按原策略保留；更改端点、登录名或认证策略会解绑。"));
        }
        section
    }

    pub(super) fn catalog_view(&self, cx: &Ctx<'_>) -> gpui::Div {
        let mut content = section("自定义 Vault")
            .child(strip().child(button(cx, "new-vault", "＋ 新建 Vault", true, |s,w,c| {
                let f = Form::new("新建 Vault", Editor::Catalog(CatalogEdit::Book(None))).field(c, "名称", "");
                s.present(f, w, c);
            })).child(tag("同一凭据可用于多个连接。连接只保存引用，导出不带自定义 Vault。")));
        for (i, book) in self.vault.books.iter().enumerate() {
            let create = book.clone();
            let rename = book.clone();
            let remove = book.clone();
            let mut group = section(&book.name).child(strip()
                .child(button(cx, format!("new-entry-{i}"), "＋ 新增凭据", true, move |s,w,c|
                    s.account_form(create.clone(), None, w, c)))
                .child(button(cx, format!("rename-book-{i}"), "改名", false, move |s,w,c| {
                    let f = Form::new("修改 Vault 名称", Editor::Catalog(CatalogEdit::Book(Some(rename.clone()))))
                        .field(c, "名称", &rename.name);
                    s.present(f, w, c);
                }))
                .child(button(cx, format!("remove-book-{i}"), "移除空库", false, move |s,w,c| {
                    let f = Form::new(&format!("移除空 Vault「{}」？不会级联删除凭据或连接。", remove.name),
                        Editor::Catalog(CatalogEdit::RemoveBook(remove.clone())));
                    s.present(f, w, c);
                })));
            for (j, account) in self.vault.accounts.iter().enumerate().filter(|(_,a)| a.binding.vault == book.id) {
                let owner = book.clone();
                let edit = account.clone();
                let delete = account.clone();
                let references = self.vault.references(account.binding);
                group = group.child(strip()
                    .child(div().flex_1().min_w_0().child(account.name.clone())
                        .child(tag(format!("{} · {} 个连接", account.username, references))))
                    .child(button(cx, format!("edit-entry-{j}"), "编辑 / 更新密码", false, move |s,w,c|
                        s.account_form(owner.clone(), Some(edit.clone()), w, c)))
                    .child(button(cx, format!("delete-entry-{j}"), "移除", false, move |s,w,c| {
                        if references > 0 {
                            s.feedback(format!("仍有 {references} 个连接在用，请先在编辑连接中改绑或解绑。"), c);
                            return;
                        }
                        let f = Form::new(&format!("移除凭据「{}」？不能撤销。", delete.name),
                            Editor::Catalog(CatalogEdit::RemoveAccount(delete.clone())));
                        s.present(f, w, c);
                    })));
            }
            content = content.child(group);
        }
        content
    }
}
