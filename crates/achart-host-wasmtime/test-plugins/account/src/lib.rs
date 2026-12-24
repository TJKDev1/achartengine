//! A compute plugin for the tests of claims (ADR 0021): it keeps an account in its private store,
//! as a paper broker does, and claims the account's name first.
//!
//! It claims the name in its Init, and reads the balance once it holds the name. Each update from
//! then on adds one to the balance and stores it, or stores the same balance again if the last
//! write failed. A node that doesn't get the name claims it again in its next update. Every update
//! outputs one row, with whether the node holds the name and the balance, which is 0 before it is
//! read.
//!
//! The answer to each write wakes the node, so one with an open account updates in every step.
//!
//! Settings: `name`, the account's name, or `main` without it, and `fails_at`, the update that
//! fails, counted from 1.

use achart_sdk::Settings;
use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema,
};
use achart_sdk::host::{HostError, Token, storage};

/// How far the node is with its account.
#[derive(Debug)]
enum Account {
    Claiming(Token<bool>),
    /// Another node holds the name.
    Taken,
    Reading(Token<Option<Vec<u8>>>),
    Open {
        balance: i64,
        /// The last write, kept to see whether it failed.
        writing: Option<Token<()>>,
    },
}

#[derive(Debug)]
struct AccountNode {
    /// The account's name, which is also the key of its balance: 8 little-endian bytes.
    name: String,
    account: Account,
    updates: i64,
    fails_at: Option<i64>,
}

impl AccountNode {
    /// Goes on with what the arrived results allow.
    fn open(&mut self) -> Result<(), HostError> {
        if let Account::Taken = self.account {
            self.account = Account::Claiming(storage::claim(&self.name)?);
        }
        if let Account::Claiming(answer) = &mut self.account
            && let Some(is_ours) = answer.take()
        {
            self.account = if is_ours? {
                Account::Reading(storage::get(&self.name)?)
            } else {
                Account::Taken
            };
        }
        if let Account::Reading(balance) = &mut self.account
            && let Some(stored) = balance.take()
        {
            self.account = Account::Open {
                balance: balance_of(stored?),
                writing: None,
            };
        }
        Ok(())
    }

    fn update_account(&mut self) -> Result<(), HostError> {
        self.open()?;
        if let Account::Open { balance, writing } = &mut self.account {
            let written = writing.as_mut().and_then(Token::take);
            if !matches!(written, Some(Err(_))) {
                *balance += 1;
            }
            *writing = Some(storage::set(&self.name, &balance.to_le_bytes())?);
        }
        Ok(())
    }
}

/// The balance in `stored`, or 0 for a new account.
fn balance_of(stored: Option<Vec<u8>>) -> i64 {
    let bytes = stored.and_then(|bytes| bytes.try_into().ok());
    bytes.map_or(0, i64::from_le_bytes)
}

impl Node for AccountNode {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![
                ColumnSpec::new("holds", ColumnType::Bool),
                ColumnSpec::new("balance", ColumnType::I64),
            ],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.updates += 1;
        if self.fails_at == Some(self.updates) {
            return Err(NodeError {
                message: "the update that fails".into(),
            });
        }
        self.update_account().map_err(|error| NodeError {
            message: error.message,
        })?;
        let (holds, balance) = match self.account {
            Account::Claiming(_) | Account::Taken => (false, 0),
            Account::Reading(_) => (true, 0),
            Account::Open { balance, .. } => (true, balance),
        };
        let row = Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(vec![context.now()])),
                Column::new("holds", ColumnValues::Bool(vec![holds])),
                Column::new("balance", ColumnValues::I64(vec![balance])),
            ],
            Some("time"),
        )
        .map_err(|error| NodeError {
            message: error.to_string(),
        })?;
        Ok(vec![vec![Change::Reset(row)]])
    }
}

fn account(settings: &Settings) -> Result<AccountNode, String> {
    let name = match settings.get("name") {
        Some(_) => settings.str("name").map_err(|error| error.to_string())?,
        None => "main",
    };
    let fails_at = match settings.get("fails_at") {
        Some(_) => Some(
            settings
                .int("fails_at")
                .map_err(|error| error.to_string())?,
        ),
        None => None,
    };
    let claiming = storage::claim(name).map_err(|error| error.message)?;
    Ok(AccountNode {
        name: name.to_owned(),
        account: Account::Claiming(claiming),
        updates: 0,
        fails_at,
    })
}

achart_sdk::compute_plugin!(
    account,
    id = "test.account",
    permissions = [achart_sdk::Permission::Storage]
);

#[cfg(test)]
mod tests;
