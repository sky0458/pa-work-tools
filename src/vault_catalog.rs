//! Named credential groups live inside the same current-user DPAPI envelope.
//! Only the two stable IDs below travel with a saved connection. Names are
//! presentation, never lookup keys. No plaintext, blobs or handles in the UI.
use super::{clean, key, Profile, Snapshot, Vault, MAX_PROTECTED_PASSWORD};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

const MAX_BOOKS: usize = 64;
const MAX_ACCOUNTS: usize = 512;
const DEFAULT_BOOK: Uuid = Uuid::from_u128(0xf0ba_a32f_f374_4a77_8f30_28cd80c05dd1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub vault: Uuid,
    pub account: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Book {
    pub id: Uuid,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub binding: Binding,
    pub name: String,
    pub username: String,
    // A stale dialog or a late connect click must not silently pick up a
    // different version of a shared credential (including password rotation).
    revision: Uuid,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Catalog {
    books: Vec<Book>,
    entries: Vec<Secret>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Secret {
    account: Account,
    protected: Vec<u8>,
}

fn valid_name(name: &str) -> bool {
    name == name.trim() && clean(name, 64)
}

fn validate_account(name: &str, username: &str) -> Result<()> {
    ensure!(valid_name(name), "凭据名称应为 1–64 字");
    ensure!(username == username.trim() && clean(username, 256)
        && username.encode_utf16().count() <= 256, "请填写有效的登录用户名");
    Ok(())
}

fn allowed(profile: &Profile, account: &Account) -> Result<()> {
    ensure!(profile.username.is_empty() || profile.username == account.username,
        "连接用户名与所选凭据不同。请清空用户名以使用凭据账号，或重新选择条目。");
    ensure!(profile.standard_login(), "公共会话、强制询问、受限管理员或远程凭据保护不能使用 Vault 密码");
    Ok(())
}

impl Book {
    pub fn standard(&self) -> bool { self.id == DEFAULT_BOOK }
}

impl Catalog {
    fn default_book(&self) -> Book {
        if let Some(book) = self.books.iter().find(|b| b.standard()) { return book.clone(); }
        let base = "保存的账号";
        let mut name = base.to_owned();
        let mut suffix = 2;
        while self.books.iter().any(|b| key(&b.name) == key(&name)) {
            name = format!("{base} ({suffix})");
            suffix += 1;
        }
        Book { id: DEFAULT_BOOK, name }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.books.is_empty() && self.entries.is_empty()
    }

    pub(super) fn validate(&self) -> Result<()> {
        ensure!(self.books.len() <= MAX_BOOKS && self.entries.len() <= MAX_ACCOUNTS,
            "最多 64 个自定义 Vault，共 512 个凭据");
        let mut names = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for book in &self.books {
            ensure!(valid_name(&book.name) && !book.id.is_nil() && ids.insert(book.id)
                && names.insert(key(&book.name)), "自定义 Vault 名称或标识重复或无效");
        }
        let mut accounts = BTreeSet::new();
        let mut labels = BTreeSet::new();
        for entry in &self.entries {
            let a = &entry.account;
            validate_account(&a.name, &a.username)?;
            ensure!(ids.contains(&a.binding.vault) && !a.binding.account.is_nil()
                && accounts.insert(a.binding.account) && !a.revision.is_nil()
                && labels.insert((a.binding.vault, key(&a.name)))
                && (1..=MAX_PROTECTED_PASSWORD).contains(&entry.protected.len()),
                "凭据所在 Vault、标识、同库名称或密文无效");
        }
        Ok(())
    }

    pub(super) fn project(&self) -> (Vec<Book>, Vec<Account>) {
        (self.books.clone(), self.entries.iter().map(|entry| entry.account.clone()).collect())
    }

    pub(super) fn import_legacy(&mut self, entries: Vec<super::LegacyCredential>)
        -> Result<std::collections::BTreeMap<u64, Account>> {
        let mut by_id = std::collections::BTreeMap::new();
        if entries.is_empty() { return Ok(by_id); }
        ensure!(entries.len() <= MAX_ACCOUNTS, "旧版共享凭据过多");
        let book = Book { id: Uuid::from_u128(1), name: "mstsc-mgr 共享账号".into() };
        let mut names = BTreeSet::new();
        for item in entries {
            ensure!(!by_id.contains_key(&item.id), "旧版共享凭据 ID 重复");
            let mut name = item.name.trim().to_owned();
            validate_account(&name, &item.username)?;
            let base = name.clone();
            let mut suffix = 2;
            while !names.insert(key(&name)) {
                name = format!("{} ({suffix})", base.chars().take(56).collect::<String>());
                suffix += 1;
            }
            let id = Uuid::from_u128(u128::from(item.id) + 1);
            let account = Account {
                binding: Binding { vault: book.id, account: id },
                name, username: item.username, revision: id,
            };
            by_id.insert(item.id, account.clone());
            self.entries.push(Secret { account, protected: super::encode_password(&item.password.0)? });
        }
        self.books.push(book);
        Ok(by_id)
    }

    // Materialize only accounts actually referenced by added connections.
    // Shared links stay shared, with a wholly new local namespace.
    pub(super) fn import_one(&mut self, incoming: &Self, reference: Binding,
        remap: &mut std::collections::BTreeMap<(bool, Uuid), Uuid>) -> Result<Binding> {
        let source = incoming.find(reference)?;
        if let Some(&new) = remap.get(&(false, reference.account)) {
            // UUIDs of entries must be unique across the incoming catalog.
            return Ok(Binding { vault: *remap.get(&(true, reference.vault)).context("共享凭据映射缺失")?, account: new });
        }
        let vault = if let Some(&known) = remap.get(&(true, reference.vault)) {
            known
        } else {
            let book = incoming.books.iter().find(|b| b.id == reference.vault).context("无法定位共享凭据库")?;
            let mut name = book.name.clone();
            let mut suffix = 2;
            while self.books.iter().any(|b| key(&b.name) == key(&name)) {
                name = format!("{} ({suffix})", book.name.chars().take(56).collect::<String>());
                suffix += 1;
            }
            let id = Uuid::new_v4();
            self.books.push(Book { id, name });
            remap.insert((true, reference.vault), id);
            id
        };
        let binding = Binding { vault, account: Uuid::new_v4() };
        remap.insert((false, reference.account), binding.account);
        let account = Account { binding, revision: Uuid::new_v4(), ..source.account.clone() };
        self.entries.push(Secret { account, protected: source.protected.clone() });
        Ok(binding)
    }

    fn find(&self, binding: Binding) -> Result<&Secret> {
        self.entries.iter().find(|s| s.account.binding == binding)
            .context("Vault 或凭据已失效，请在编辑连接中重新选择或解除绑定")
    }

    fn check_book(&self, book: &Book) -> Result<()> {
        ensure!(self.books.contains(book), "该 Vault 已变化，请刷新");
        Ok(())
    }

    fn check_account(&self, expected: &Account) -> Result<&Secret> {
        let secret = self.find(expected.binding)?;
        ensure!(secret.account == *expected, "凭据已更新，请刷新后重新选择");
        Ok(secret)
    }
}

impl Snapshot {
    pub fn account(&self, profile: &Profile) -> Result<Option<&Account>> {
        let Some(binding) = profile.binding else { return Ok(None); };
        let account = self.accounts.iter().find(|a| a.binding == binding)
            .context("Vault 或凭据缺失，请编辑连接并重新选择或解绑")?;
        allowed(profile, account)?;
        Ok(Some(account))
    }

    pub fn references(&self, binding: Binding) -> usize {
        self.profiles.connections.iter().filter(|p| p.binding == Some(binding)).count()
    }
}

impl Vault {
    pub fn save_book(&mut self, prior: Option<&Book>, name: String) -> Result<()> {
        ensure!(valid_name(&name), "请输入 1–64 字的 Vault 名称");
        if let Some(old) = prior { self.catalog.check_book(old)?; }
        let id = prior.map_or_else(Uuid::new_v4, |b| b.id);
        ensure!(!self.catalog.books.iter().any(|b| b.id != id && key(&b.name) == key(&name)),
            "已有同名 Vault");
        if let Some(current) = self.catalog.books.iter_mut().find(|b| b.id == id) {
            current.name = name;
        } else {
            ensure!(self.catalog.books.len() < MAX_BOOKS, "最多创建 64 个 Vault");
            self.catalog.books.push(Book { id, name });
        }
        Ok(())
    }

    pub fn remove_book(&mut self, book: &Book) -> Result<()> {
        self.catalog.check_book(book)?;
        ensure!(!self.catalog.entries.iter().any(|s| s.account.binding.vault == book.id)
            && !self.connections.iter().any(|e| e.profile.binding.is_some_and(|b| b.vault == book.id)),
            "Vault 尚有凭据或连接引用。请先逐一改绑或解绑，再移除凭据。");
        self.catalog.books.retain(|b| b.id != book.id);
        Ok(())
    }

    fn in_use(&self, binding: Binding) -> usize {
        self.connections.iter().filter(|e| e.profile.binding == Some(binding)).count()
    }

    pub fn check_account_destination(&self, book: Option<&Book>, old: Option<&Account>, name: &str, username: &str) -> Result<()> {
        if let Some(book) = book {
            self.catalog.check_book(book)?;
            self.check_account_fields(book.id, old, name, username)
        } else {
            ensure!(old.is_none(), "编辑已有账号必须保留原分组");
            let default = self.catalog.default_book();
            ensure!(self.catalog.books.len() < MAX_BOOKS || self.catalog.books.contains(&default),
                "保存账号的默认区不可创建，请在已有高级分组添加");
            self.check_account_fields(default.id, old, name, username)
        }
    }

    pub fn save_default_account(&mut self, name: String, username: String, protected: Vec<u8>) -> Result<()> {
        self.check_account_destination(None, None, &name, &username)?;
        ensure!((1..=MAX_PROTECTED_PASSWORD).contains(&protected.len()), "无法保存此凭据");
        let book = self.catalog.default_book();
        if !self.catalog.books.contains(&book) { self.catalog.books.push(book.clone()); }
        self.save_account(&book, None, name, username, Some(protected))
    }

    fn check_account_fields(&self, vault: Uuid, old: Option<&Account>, name: &str, username: &str) -> Result<()> {
        validate_account(name, username)?;
        ensure!(!self.catalog.entries.iter().any(|s| s.account.binding.vault == vault
            && Some(&s.account) != old && key(&s.account.name) == key(name)),
            "此 Vault 已有同名凭据");
        if let Some(old) = old {
            self.catalog.check_account(old)?;
            ensure!(old.binding.vault == vault, "不能跨分组改写账号");
            let count = self.in_use(old.binding);
            ensure!(old.username == username || count == 0,
                "已有 {count} 个连接使用此账号。请先新增凭据并改绑或解绑，再修改用户名。");
        } else {
            ensure!(self.catalog.entries.len() < MAX_ACCOUNTS, "凭据数量已达上限");
        }
        Ok(())
    }

    pub fn save_account(&mut self, book: &Book, old: Option<&Account>, name: String,
                        username: String, protected: Option<Vec<u8>>) -> Result<()> {
        self.check_account_destination(Some(book), old, &name, &username)?;
        ensure!(protected.is_some() || old.is_some_and(|a| a.username == username),
            "新增凭据或修改用户名时，必须在 Windows 窗口重新输入密码");
        if let Some(blob) = protected.as_ref() {
            ensure!((1..=MAX_PROTECTED_PASSWORD).contains(&blob.len()), "无法保存此凭据");
        }
        if let Some(old) = old {
            let current = self.catalog.entries.iter_mut().find(|s| &s.account == old)
                .context("凭据已改变，请刷新")?;
            current.account.name = name;
            current.account.username = username;
            current.account.revision = Uuid::new_v4();
            if let Some(blob) = protected { current.protected = blob; }
        } else {
            let binding = Binding { vault: book.id, account: Uuid::new_v4() };
            let account = Account { binding, name, username, revision: Uuid::new_v4() };
            self.catalog.entries.push(Secret { account, protected: protected.context("请输入密码")? });
        }
        Ok(())
    }

    pub fn remove_account(&mut self, account: &Account) -> Result<()> {
        self.catalog.check_account(account)?;
        let count = self.in_use(account.binding);
        ensure!(count == 0, "仍有 {count} 个连接使用此凭据，请先编辑连接并改绑或解绑");
        self.catalog.entries.retain(|s| s.account.binding != account.binding);
        Ok(())
    }

    /// Resolve against a freshly read file, never a UI copy or a display name.
    pub(super) fn resolve_named<'a>(&'a self, profile: &Profile, expected: Option<&Account>)
        -> Result<(Profile, &'a [u8])> {
        let reference = profile.binding.context("未选择凭据")?;
        let actual = self.catalog.find(reference)?;
        if let Some(expected) = expected {
            ensure!(actual.account == *expected, "凭据已变化。请刷新后再次确认账号。");
        }
        allowed(profile, &actual.account)?;
        let mut transient = profile.clone();
        transient.username = actual.account.username.clone();
        Ok((transient, &actual.protected))
    }

    pub fn edit_selected(&mut self, old: Option<&Profile>, mut profile: Profile,
                         selected: Option<&Account>, explicitly_selected: bool) -> Result<()> {
        profile.binding = None;
        if let Some(account) = selected {
            self.catalog.check_account(account)?;
            allowed(&profile, account)?;
            if let Some(before) = old {
                ensure!(explicitly_selected || (before.binding == Some(account.binding)
                    && before.host.eq_ignore_ascii_case(&profile.host) && before.port == profile.port),
                    "连接目标或绑定已改变。请再次点选凭据确认用于此目标，或选择不使用。");
            }
            profile.username.clear();
            profile.binding = Some(account.binding);
        }
        self.edit(old, profile)
    }
}
