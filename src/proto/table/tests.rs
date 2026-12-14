use std::collections::HashSet;

use super::*;

#[test]
fn sp_table_names_are_unique_and_known() {
    let mut seen = HashSet::new();
    for (sp, field) in SP_TABLE {
        assert!(seen.insert(*sp), "duplicate stored procedure {sp}");
        assert!(LsTable::has_field(field), "{sp} -> {field}");
    }
    assert_eq!(sp_table_lookup("insertMessage"), Some("LSInsertMessage"));
    assert_eq!(sp_table_lookup("noSuchProc"), None);
}

#[test]
fn first_block_v4_prefers_v4_rows_and_converts_old_ones() {
    let mut t = LsTable::default();
    assert!(
        t.get_ls_execute_first_block_for_sync_transaction_v4()
            .is_empty()
    );

    t.ls_execute_first_block_for_sync_transaction
        .push(LsExecuteFirstBlockForSyncTransaction {
            database_id: 1,
            next_cursor: "old".into(),
            ..Default::default()
        });
    let v4 = t.get_ls_execute_first_block_for_sync_transaction_v4();
    assert_eq!(v4.len(), 1);
    assert_eq!(v4[0].database_id, 1);
    assert_eq!(v4[0].next_cursor, "old");
    assert_eq!(v4[0].current_seq_id, 0);

    t.ls_execute_first_block_for_sync_transaction_v4.push(
        LsExecuteFirstBlockForSyncTransactionV4 {
            database_id: 95,
            next_cursor: "new".into(),
            ..Default::default()
        },
    );
    let v4 = t.get_ls_execute_first_block_for_sync_transaction_v4();
    assert_eq!(v4.len(), 1);
    assert_eq!(v4[0].database_id, 95);
}

#[test]
fn unknown_names_are_deduplicated() {
    let mut t = LsTable::default();
    t.add_unknown("a");
    t.add_unknown("a");
    t.add_unknown("b");
    assert_eq!(t.unknown, vec!["a".to_string(), "b".to_string()]);
}
