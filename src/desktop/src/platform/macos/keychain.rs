//! Keep secrets out of preferences, CLI arguments and diagnostic output.
use super::{BAD_KEY, Endpoint, Result, check, target};
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};

fn service() -> String {
    format!("{}.rewrite", crate::storage::profile_name())
}
const NOT_FOUND: i32 = -25300; // errSecItemNotFound
const VAULT: &str = "无法访问登录钥匙串，请检查钥匙串和访问授权";

fn account(addr: &Endpoint, model: &str) -> Result<String> {
    let name = target(addr, model);
    String::from_utf16(&name[..name.len() - 1]).map_err(|_| VAULT)
}

pub(in crate::platform::model) fn read(addr: &Endpoint, model: &str) -> Result<String> {
    let account = account(addr, model)?;
    match get_generic_password(&service(), &account) {
        Ok(data) => {
            let text = String::from_utf8(data).map_err(|_| BAD_KEY)?;
            check(&text)?;
            Ok(text)
        }
        Err(e) if e.code() == NOT_FOUND => Ok(String::new()),
        Err(_) => Err(VAULT),
    }
}

pub(in crate::platform::model) fn save(addr: &Endpoint, model: &str, key: &str) -> Result<()> {
    let account = account(addr, model)?;
    if key.is_empty() {
        return match delete_generic_password(&service(), &account) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == NOT_FOUND => Ok(()),
            Err(_) => Err(VAULT),
        };
    }
    check(key)?;
    set_generic_password(&service(), &account, key.as_bytes()).map_err(|_| VAULT)
}
