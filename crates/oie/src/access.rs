use anyhow::{Result, ensure};
use axum::http::{HeaderMap, StatusCode};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Public,
    Reader,
    Admin,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Reader => "reader",
            Self::Admin => "admin",
        }
    }
}

#[derive(Clone, Default)]
pub struct ApiAccess {
    reader: Option<[u8; 32]>,
    admin: Option<[u8; 32]>,
}

fn equal(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0_u8, |v, (a, b)| v | (a ^ b)) == 0
}

impl ApiAccess {
    pub fn new(reader: Option<&str>, admin: Option<&str>) -> Result<Self> {
        let digest = |token: Option<&str>| -> Result<Option<[u8; 32]>> {
            token
                .map(|value| {
                    ensure!(
                        (32..=512).contains(&value.len())
                            && value.bytes().all(|b| b.is_ascii_graphic()),
                        "API tokens must contain 32..512 non-whitespace ASCII characters"
                    );
                    Ok(Sha256::digest(value.as_bytes()).into())
                })
                .transpose()
        };
        let access = Self {
            reader: digest(reader)?,
            admin: digest(admin)?,
        };
        ensure!(
            !matches!((&access.reader,&access.admin),(Some(a),Some(b)) if equal(a,b)),
            "reader and admin tokens must differ"
        );
        Ok(access)
    }

    pub fn from_env() -> Result<Self> {
        let reader = std::env::var("OIE_READER_TOKEN").ok();
        let admin = std::env::var("OIE_ADMIN_TOKEN").ok();
        Self::new(reader.as_deref(), admin.as_deref())
    }

    pub fn authorize(&self, headers: &HeaderMap, required: Role) -> Result<Role, StatusCode> {
        let values = headers.get_all("authorization");
        let role = if values.iter().next().is_none() {
            Role::Public
        } else {
            if values.iter().count() != 1 {
                return Err(StatusCode::UNAUTHORIZED);
            }
            let token = values
                .iter()
                .next()
                .and_then(|h| h.to_str().ok())
                .and_then(|s| s.strip_prefix("Bearer "))
                .filter(|s| (32..=512).contains(&s.len()))
                .ok_or(StatusCode::UNAUTHORIZED)?;
            let digest: [u8; 32] = Sha256::digest(token.as_bytes()).into();
            let admin = self.admin.as_ref().is_some_and(|key| equal(key, &digest));
            let reader = self.reader.as_ref().is_some_and(|key| equal(key, &digest));
            if admin {
                Role::Admin
            } else if reader {
                Role::Reader
            } else {
                return Err(StatusCode::UNAUTHORIZED);
            }
        };
        if role >= required {
            Ok(role)
        } else if role == Role::Public {
            Err(StatusCode::UNAUTHORIZED)
        } else {
            Err(StatusCode::FORBIDDEN)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_denies_privileged_access_and_roles_do_not_escalate() {
        let mut headers = HeaderMap::new();
        assert_eq!(
            ApiAccess::default().authorize(&headers, Role::Reader).err(),
            Some(StatusCode::UNAUTHORIZED)
        );
        let reader = "r".repeat(40);
        let admin = "a".repeat(40);
        let access = ApiAccess::new(Some(&reader), Some(&admin)).unwrap();
        headers.insert("authorization", format!("Bearer {reader}").parse().unwrap());
        assert!(access.authorize(&headers, Role::Reader).is_ok());
        assert_eq!(
            access.authorize(&headers, Role::Admin).err(),
            Some(StatusCode::FORBIDDEN)
        );
        headers.append("authorization", format!("Bearer {admin}").parse().unwrap());
        assert_eq!(
            access.authorize(&headers, Role::Reader).err(),
            Some(StatusCode::UNAUTHORIZED)
        );
        assert!(ApiAccess::new(Some(&reader), Some(&reader)).is_err());
    }
}
