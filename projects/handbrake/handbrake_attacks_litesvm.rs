// Handbrake attack tests (reference program). Runs the compiled program in LiteSVM and moves the clock forward.
// Written AI assisted under my direction during the Dev3pack Global Hackathon, Nov 2026. 18 of 18 passed.
use borsh::BorshSerialize;
use litesvm::LiteSVM;
use sha2::{Digest, Sha256};
use solana_sdk::{
    clock::Clock,
    instruction::{AccountMeta, Instruction},
    native_token::LAMPORTS_PER_SOL,
    pubkey::Pubkey,
    signature::{Keypair, Signer},
    system_program,
    transaction::Transaction,
};

const SO: &str = "../programs/handbrake/target/deploy/handbrake.so"; // build the reference program first
const DELAY: i64 = 60;

fn pid() -> Pubkey { Pubkey::new_from_array([7u8; 32]) }
fn disc(n: &str) -> [u8; 8] { let h = Sha256::digest(format!("global:{n}").as_bytes()); h[..8].try_into().unwrap() }
fn vault_pda(owner: &Pubkey) -> Pubkey { Pubkey::find_program_address(&[b"vault", owner.as_ref()], &pid()).0 }
fn req_pda(vault: &Pubkey, id: u64) -> Pubkey { Pubkey::find_program_address(&[b"request", vault.as_ref(), &id.to_le_bytes()], &pid()).0 }

struct T { svm: LiteSVM, owner: Keypair, guardian: Keypair, attacker: Keypair, dest: Keypair }

fn setup() -> T {
    let mut svm = LiteSVM::new();
    svm.add_program_from_file(pid(), SO).expect("load program");
    let (owner, guardian, attacker, dest) = (Keypair::new(), Keypair::new(), Keypair::new(), Keypair::new());
    for k in [&owner, &guardian, &attacker, &dest] { svm.airdrop(&k.pubkey(), 100 * LAMPORTS_PER_SOL).unwrap(); }
    T { svm, owner, guardian, attacker, dest }
}

fn send(t: &mut T, ix: Instruction, signers: &[&Keypair]) -> Result<(), String> {
    t.svm.expire_blockhash();
    let tx = Transaction::new_signed_with_payer(&[ix], Some(&signers[0].pubkey()), signers, t.svm.latest_blockhash());
    t.svm.send_transaction(tx).map(|_| ()).map_err(|e| format!("{:?}", e.err))
}
fn send_many(t: &mut T, ixs: Vec<Instruction>, signers: &[&Keypair]) -> Result<(), String> {
    t.svm.expire_blockhash();
    let tx = Transaction::new_signed_with_payer(&ixs, Some(&signers[0].pubkey()), signers, t.svm.latest_blockhash());
    t.svm.send_transaction(tx).map(|_| ()).map_err(|e| format!("{:?}", e.err))
}

fn ix_init(owner: &Pubkey, guardian: Pubkey, delay: i64) -> Instruction {
    let mut d = disc("initialize_vault").to_vec(); guardian.serialize(&mut d).unwrap(); delay.serialize(&mut d).unwrap();
    Instruction::new_with_bytes(pid(), &d, vec![AccountMeta::new(*owner, true), AccountMeta::new(vault_pda(owner), false), AccountMeta::new_readonly(system_program::id(), false)])
}
fn ix_deposit(owner: &Pubkey, amount: u64) -> Instruction {
    let mut d = disc("deposit").to_vec(); amount.serialize(&mut d).unwrap();
    Instruction::new_with_bytes(pid(), &d, vec![AccountMeta::new(*owner, true), AccountMeta::new(vault_pda(owner), false), AccountMeta::new_readonly(system_program::id(), false)])
}
fn ix_request(signer: &Pubkey, vault_owner: &Pubkey, id: u64, amount: u64, dest: Pubkey) -> Instruction {
    let v = vault_pda(vault_owner);
    let mut d = disc("request_withdrawal").to_vec(); amount.serialize(&mut d).unwrap(); dest.serialize(&mut d).unwrap();
    Instruction::new_with_bytes(pid(), &d, vec![AccountMeta::new(*signer, true), AccountMeta::new(v, false), AccountMeta::new(req_pda(&v, id), false), AccountMeta::new_readonly(system_program::id(), false)])
}
fn ix_cancel(signer: &Pubkey, vault_owner: &Pubkey, id: u64) -> Instruction {
    let v = vault_pda(vault_owner);
    Instruction::new_with_bytes(pid(), &disc("cancel_withdrawal"), vec![AccountMeta::new_readonly(*signer, true), AccountMeta::new(v, false), AccountMeta::new(req_pda(&v, id), false)])
}
fn ix_execute(signer: &Pubkey, vault_owner: &Pubkey, id: u64, dest: Pubkey) -> Instruction {
    let v = vault_pda(vault_owner);
    Instruction::new_with_bytes(pid(), &disc("execute_withdrawal"), vec![AccountMeta::new_readonly(*signer, true), AccountMeta::new(v, false), AccountMeta::new(req_pda(&v, id), false), AccountMeta::new(dest, false)])
}

struct VaultS { pending: u64, next: u64, guardian: Pubkey, delay: i64 }
fn vault_state(t: &T) -> VaultS {
    let a = t.svm.get_account(&vault_pda(&t.owner.pubkey())).unwrap(); let d = &a.data[8..];
    VaultS { guardian: Pubkey::new_from_array(d[32..64].try_into().unwrap()), delay: i64::from_le_bytes(d[64..72].try_into().unwrap()),
             pending: u64::from_le_bytes(d[72..80].try_into().unwrap()), next: u64::from_le_bytes(d[80..88].try_into().unwrap()) }
}
struct ReqS { amount: u64, created: i64, exec: i64, status: u8 }
fn req_state(t: &T, id: u64) -> ReqS {
    let v = vault_pda(&t.owner.pubkey()); let a = t.svm.get_account(&req_pda(&v, id)).unwrap(); let d = &a.data[8..];
    ReqS { amount: u64::from_le_bytes(d[40..48].try_into().unwrap()), created: i64::from_le_bytes(d[80..88].try_into().unwrap()),
           exec: i64::from_le_bytes(d[88..96].try_into().unwrap()), status: d[96] }
}
fn lamports(t: &T, k: &Pubkey) -> u64 { t.svm.get_account(k).map(|a| a.lamports).unwrap_or(0) }
fn warp(t: &mut T, secs: i64) { let mut c: Clock = t.svm.get_sysvar(); c.unix_timestamp += secs; t.svm.set_sysvar(&c); }
fn ready(t: &mut T, sol: u64) {
    let (o, g) = (t.owner.pubkey(), t.guardian.pubkey());
    let ow = t.owner.insecure_clone();
    send(t, ix_init(&o, g, DELAY), &[&ow]).unwrap();
    send(t, ix_deposit(&o, sol * LAMPORTS_PER_SOL), &[&ow]).unwrap();
}
fn has(e: &Result<(), String>, code: u32) -> bool { matches!(e, Err(s) if s.contains(&format!("Custom({code})"))) }
// Anchor custom error codes start at 6000, in enum order.
const GUARDIAN_EQUALS_OWNER: u32 = 6000; const DELAY_OUT_OF_RANGE: u32 = 6001; const INVALID_AMOUNT: u32 = 6002;
const INSUFFICIENT: u32 = 6003; const UNAUTHORIZED: u32 = 6004; const NOT_PENDING: u32 = 6005; const DELAY_NOT_ELAPSED: u32 = 6006;
const DEST_MISMATCH: u32 = 6007;

#[test] fn t01_create_vault_once() {
    let mut t = setup(); let o = t.owner.insecure_clone(); let g = t.guardian.pubkey();
    send(&mut t, ix_init(&o.pubkey(), g, DELAY), &[&o]).unwrap();
    let s = vault_state(&t); assert_eq!(s.guardian, g); assert_eq!(s.delay, DELAY);
    assert!(send(&mut t, ix_init(&o.pubkey(), g, DELAY), &[&o]).is_err(), "second create must fail");
}
#[test] fn t02_bad_guardian_or_delay() {
    let mut t = setup(); let o = t.owner.insecure_clone(); let g = t.guardian.pubkey();
    assert!(has(&send(&mut t, ix_init(&o.pubkey(), o.pubkey(), DELAY), &[&o]), GUARDIAN_EQUALS_OWNER));
    assert!(has(&send(&mut t, ix_init(&o.pubkey(), g, 29), &[&o]), DELAY_OUT_OF_RANGE));
    assert!(has(&send(&mut t, ix_init(&o.pubkey(), g, 7 * 86400 + 1), &[&o]), DELAY_OUT_OF_RANGE));
}
#[test] fn t03_deposit_increases_balance() {
    let mut t = setup(); let o = t.owner.insecure_clone();
    let g = t.guardian.pubkey(); send(&mut t, ix_init(&o.pubkey(), g, DELAY), &[&o]).unwrap();
    let before = lamports(&t, &vault_pda(&o.pubkey()));
    send(&mut t, ix_deposit(&o.pubkey(), 5 * LAMPORTS_PER_SOL), &[&o]).unwrap();
    assert_eq!(lamports(&t, &vault_pda(&o.pubkey())) - before, 5 * LAMPORTS_PER_SOL);
}
#[test] fn t04_request_is_pending_with_times() {
    let mut t = setup(); ready(&mut t, 10); let o = t.owner.insecure_clone(); let d = t.dest.pubkey();
    let now = t.svm.get_sysvar::<Clock>().unix_timestamp;
    send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 0, LAMPORTS_PER_SOL, d), &[&o]).unwrap();
    let r = req_state(&t, 0); assert_eq!(r.status, 0); assert_eq!(r.created, now); assert_eq!(r.exec, now + DELAY);
    assert_eq!(vault_state(&t).pending, LAMPORTS_PER_SOL);
}
#[test] fn t05_execute_before_delay_fails() {
    let mut t = setup(); ready(&mut t, 10); let o = t.owner.insecure_clone(); let d = t.dest.pubkey();
    send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 0, LAMPORTS_PER_SOL, d), &[&o]).unwrap();
    warp(&mut t, DELAY - 1);
    assert!(has(&send(&mut t, ix_execute(&o.pubkey(), &o.pubkey(), 0, d), &[&o]), DELAY_NOT_ELAPSED));
}
#[test] fn t06_execute_after_delay_moves_exact_amount() {
    let mut t = setup(); ready(&mut t, 10); let o = t.owner.insecure_clone(); let d = t.dest.pubkey();
    send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 0, 3 * LAMPORTS_PER_SOL, d), &[&o]).unwrap();
    warp(&mut t, DELAY);
    let before = lamports(&t, &d);
    send(&mut t, ix_execute(&o.pubkey(), &o.pubkey(), 0, d), &[&o]).unwrap();
    assert_eq!(lamports(&t, &d) - before, 3 * LAMPORTS_PER_SOL);
    assert_eq!(req_state(&t, 0).status, 2); assert_eq!(vault_state(&t).pending, 0);
}
#[test] fn t07_guardian_cancels() {
    let mut t = setup(); ready(&mut t, 10); let (o, g) = (t.owner.insecure_clone(), t.guardian.insecure_clone()); let d = t.dest.pubkey();
    send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 0, LAMPORTS_PER_SOL, d), &[&o]).unwrap();
    send(&mut t, ix_cancel(&g.pubkey(), &o.pubkey(), 0), &[&g]).unwrap();
    assert_eq!(req_state(&t, 0).status, 1);
}
#[test] fn t08_nobody_else_can_cancel() {
    let mut t = setup(); ready(&mut t, 10); let (o, a) = (t.owner.insecure_clone(), t.attacker.insecure_clone()); let d = t.dest.pubkey();
    send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 0, LAMPORTS_PER_SOL, d), &[&o]).unwrap();
    assert!(has(&send(&mut t, ix_cancel(&o.pubkey(), &o.pubkey(), 0), &[&o]), UNAUTHORIZED), "owner cannot cancel");
    assert!(has(&send(&mut t, ix_cancel(&a.pubkey(), &o.pubkey(), 0), &[&a]), UNAUTHORIZED), "attacker cannot cancel");
    assert_eq!(req_state(&t, 0).status, 0);
}
#[test] fn t09_guardian_cannot_request_or_execute() {
    let mut t = setup(); ready(&mut t, 10); let (o, g) = (t.owner.insecure_clone(), t.guardian.insecure_clone()); let d = t.dest.pubkey();
    // Guardian tries to request from the owner's vault.
    assert!(send(&mut t, ix_request(&g.pubkey(), &o.pubkey(), 0, LAMPORTS_PER_SOL, g.pubkey()), &[&g]).is_err());
    send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 0, LAMPORTS_PER_SOL, d), &[&o]).unwrap();
    warp(&mut t, DELAY);
    assert!(send(&mut t, ix_execute(&g.pubkey(), &o.pubkey(), 0, d), &[&g]).is_err());
    assert_eq!(req_state(&t, 0).status, 0);
}
#[test] fn t10_cancelled_cannot_execute() {
    let mut t = setup(); ready(&mut t, 10); let (o, g) = (t.owner.insecure_clone(), t.guardian.insecure_clone()); let d = t.dest.pubkey();
    send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 0, LAMPORTS_PER_SOL, d), &[&o]).unwrap();
    send(&mut t, ix_cancel(&g.pubkey(), &o.pubkey(), 0), &[&g]).unwrap();
    warp(&mut t, DELAY);
    assert!(has(&send(&mut t, ix_execute(&o.pubkey(), &o.pubkey(), 0, d), &[&o]), NOT_PENDING));
}
#[test] fn t11_executed_cannot_execute_again() {
    let mut t = setup(); ready(&mut t, 10); let o = t.owner.insecure_clone(); let d = t.dest.pubkey();
    send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 0, LAMPORTS_PER_SOL, d), &[&o]).unwrap();
    warp(&mut t, DELAY);
    send(&mut t, ix_execute(&o.pubkey(), &o.pubkey(), 0, d), &[&o]).unwrap();
    assert!(has(&send(&mut t, ix_execute(&o.pubkey(), &o.pubkey(), 0, d), &[&o]), NOT_PENDING));
}
#[test] fn t12_wrong_destination_fails() {
    let mut t = setup(); ready(&mut t, 10); let (o, a) = (t.owner.insecure_clone(), t.attacker.pubkey()); let d = t.dest.pubkey();
    send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 0, LAMPORTS_PER_SOL, d), &[&o]).unwrap();
    warp(&mut t, DELAY);
    assert!(has(&send(&mut t, ix_execute(&o.pubkey(), &o.pubkey(), 0, a), &[&o]), DEST_MISMATCH));
}
#[test] fn t13_cannot_exceed_available_even_split() {
    let mut t = setup(); ready(&mut t, 10); let o = t.owner.insecure_clone(); let d = t.dest.pubkey();
    assert!(has(&send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 0, 11 * LAMPORTS_PER_SOL, d), &[&o]), INSUFFICIENT));
    send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 0, 6 * LAMPORTS_PER_SOL, d), &[&o]).unwrap();
    // 6 is reserved, so another 6 must fail even though the vault still holds 10.
    assert!(has(&send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 1, 6 * LAMPORTS_PER_SOL, d), &[&o]), INSUFFICIENT));
    send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 1, 4 * LAMPORTS_PER_SOL, d), &[&o]).unwrap();
    assert!(has(&send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 2, 1, d), &[&o]), INSUFFICIENT));
}
#[test] fn t14_split_attack_ten_requests_guardian_cancels_all() {
    let mut t = setup(); ready(&mut t, 10); let (o, g) = (t.owner.insecure_clone(), t.guardian.insecure_clone()); let a = t.attacker.pubkey();
    for id in 0..10 { send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), id, LAMPORTS_PER_SOL / 2, a), &[&o]).unwrap(); }
    assert_eq!(vault_state(&t).next, 10);
    for id in 0..10 { assert_eq!(req_state(&t, id).status, 0); }
    // Cancel all in one transaction, the way the Cancel all button will.
    let ixs = (0..10).map(|id| ix_cancel(&g.pubkey(), &o.pubkey(), id)).collect();
    send_many(&mut t, ixs, &[&g]).unwrap();
    for id in 0..10 { assert_eq!(req_state(&t, id).status, 1); }
    assert_eq!(vault_state(&t).pending, 0);
    warp(&mut t, DELAY);
    for id in 0..10 { assert!(send(&mut t, ix_execute(&o.pubkey(), &o.pubkey(), id, a), &[&o]).is_err()); }
}
#[test] fn t15_cancel_restores_available() {
    let mut t = setup(); ready(&mut t, 10); let (o, g) = (t.owner.insecure_clone(), t.guardian.insecure_clone()); let d = t.dest.pubkey();
    send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 0, 10 * LAMPORTS_PER_SOL, d), &[&o]).unwrap();
    assert!(has(&send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 1, 1, d), &[&o]), INSUFFICIENT));
    send(&mut t, ix_cancel(&g.pubkey(), &o.pubkey(), 0), &[&g]).unwrap();
    send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 1, 10 * LAMPORTS_PER_SOL, d), &[&o]).unwrap();
}
#[test] fn t16_zero_amount_fails() {
    let mut t = setup(); ready(&mut t, 10); let o = t.owner.insecure_clone(); let d = t.dest.pubkey();
    assert!(has(&send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 0, 0, d), &[&o]), INVALID_AMOUNT));
    assert!(has(&send(&mut t, ix_deposit(&o.pubkey(), 0), &[&o]), INVALID_AMOUNT));
}
// Extra attacks beyond the brief.
#[test] fn t17_attacker_cannot_use_owner_vault() {
    let mut t = setup(); ready(&mut t, 10); let a = t.attacker.insecure_clone(); let o = t.owner.pubkey();
    // Attacker signs with its own key but points at the owner's vault.
    assert!(send(&mut t, ix_request(&a.pubkey(), &o, 0, LAMPORTS_PER_SOL, a.pubkey()), &[&a]).is_err());
}
#[test] fn t18_cannot_drain_rent() {
    let mut t = setup(); ready(&mut t, 10); let o = t.owner.insecure_clone(); let d = t.dest.pubkey();
    send(&mut t, ix_request(&o.pubkey(), &o.pubkey(), 0, 10 * LAMPORTS_PER_SOL, d), &[&o]).unwrap();
    warp(&mut t, DELAY);
    send(&mut t, ix_execute(&o.pubkey(), &o.pubkey(), 0, d), &[&o]).unwrap();
    assert!(lamports(&t, &vault_pda(&o.pubkey())) > 0, "vault keeps its rent");
}
