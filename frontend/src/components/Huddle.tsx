// Adapted from Bencho’s Huddle (MIT). https://bencho.dev/licence
import { useLayoutEffect, useRef, useState } from "react";
import { GradientAvatar } from "@outpacelabs/avatars";
import { Plus, Trash2, UsersRound } from "lucide-react";
import { AnimatePresence, motion, useReducedMotion } from "framer-motion";
import { AccountForm, accountKey, type Account } from "./AccountForm";
import { isTauri } from "@tauri-apps/api/core";
import { CliAccount } from "./CliAccount";
import { sources } from "./ImageAccordion";
import "./Huddle.css";

/* ══ Huddle ════════════════════════════════════════════════
   A voice room with two people in it. Join and your orb pops in
   beside theirs, the others shuffle up to make room, and a sound
   wave plays in the middle of whoever is talking; leave and the room closes up
   again.

   ── THE ROOM MAKES ROOM ───────────────────────────────────
   The orbs are a row that lays itself out, and each one animates its
   own change of place. So a fourth arriving is not a fourth being
   placed: it is three moving over and one growing into the gap they
   leave, and it leaving is the same thing backwards. Who is talking
   only shows while you are in the room; before that nobody is marked
   as talking and nothing runs. */

/* ── inlined from site/orb ──────────────────────── */
/* ══ the orb ═══════════════════════════════════════════════
   A voice, drawn. Lifted out of Sounds.tsx when the overlay
   arrived and needed the same disc at three times the size —
   one file, because the alternative is two hue tables that
   agree until somebody retunes a note.

   Everything here is derived from VOICES. Nothing about a
   sound is written down twice. */

function family(hue: number): string[] {
  return [hsl(hue, 88, 64), hsl(hue + 34, 84, 58), hsl(hue - 20, 90, 68)];
}

/* hsl to hex, because the library takes hex and the palette
   above is reasoned about in degrees */
function hsl(h: number, s: number, l: number): string {
  const a = (s / 100) * Math.min(l / 100, 1 - l / 100);
  const f = (n: number) => {
    const k = (n + ((h % 360) + 360) / 30) % 12;
    const v = l / 100 - a * Math.max(-1, Math.min(k - 3, 9 - k, 1));
    return Math.round(255 * v)
      .toString(16)
      .padStart(2, "0");
  };
  return `#${f(0)}${f(8)}${f(4)}`;
}

const storageKey = "kicooper.kiro-accounts.v1";

function readAccounts(): Account[] {
  const stored: unknown = JSON.parse(localStorage.getItem(storageKey) ?? "[]");
  if (!Array.isArray(stored) || !stored.every(account =>
    account && typeof account.email === "string" && typeof account.name === "string"
  )) throw new Error("读取账户失败，请检查本机存储。");
  return stored;
}

const leaf = family(86);

export function Huddle() {
  const [accounts, setAccounts] = useState<Account[]>([]);
  const [selectedKey, setSelectedKey] = useState("");
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [error, setError] = useState("");
  const [pending, setPending] = useState(false);
  const addButton = useRef<HTMLButtonElement>(null);
  const reduced = useReducedMotion();
  const selected = accounts.find(account => accountKey(account) === selectedKey) ?? accounts[0];

  useLayoutEffect(() => {
    function refresh() {
      try { setAccounts(readAccounts()); }
      catch { setError("无法读取本机账户记录。"); }
    }
    refresh();
    function sync(event: StorageEvent) {
      if (event.key === storageKey || event.key === null) refresh();
    }
    window.addEventListener("storage", sync);
    return () => window.removeEventListener("storage", sync);
  }, []);

  async function update(change: (current: Account[]) => Account[]) {
    setPending(true);
    setError("");
    try {
      function write() {
        const next = change(readAccounts());
        localStorage.setItem(storageKey, JSON.stringify(next));
        setAccounts(next);
      }
      if (navigator.locks) await navigator.locks.request(storageKey, write);
      else write();
      setAdding(false);
      setRemoving(false);
      requestAnimationFrame(() => addButton.current?.focus({ preventScroll: true }));
    } catch (cause) {
      setError(cause instanceof Error && cause.message === "该邮箱已添加。"
        ? cause.message : "账户记录未保存，请检查本机存储后重试。");
    } finally {
      setPending(false);
    }
  }

  function add(account: Account) {
    const key = accountKey(account);
    void update(current => {
      if (current.some(item => accountKey(item) === key)) throw new Error("该邮箱已添加。");
      return [...current, account];
    });
    setSelectedKey(key);
  }

  return <section className="hdl">
    <div className="section-heading page-heading">
      <h2>{adding ? "添加账户" : "账户"}</h2>
      {!adding && <button type="button" ref={addButton} className="action primary" onClick={() => {
        setAdding(true); setRemoving(false); setError("");
      }}><Plus size={16}/>添加账户</button>}
    </div>
    {adding ? <AccountForm pending={pending} onSave={add} clearError={() => setError("")}
      onCancel={() => {
        setAdding(false); setError(""); requestAnimationFrame(() => addButton.current?.focus());
      }} /> : <>
      {isTauri() && <CliAccount />}
      {accounts.length === 0 && <div className="empty-accounts">
        <UsersRound size={30} strokeWidth={1.5}/><h3>暂无本地账户</h3>
        <p>可在本机记录 Kiro 账户的邮箱和登录方式。</p>
      </div>}
      {accounts.length > 0 && (
        <div className="hdl-room" role="group" aria-label="账户列表">
          <AnimatePresence initial={false} mode="popLayout">
            {accounts.map(account => <motion.button key={accountKey(account)} type="button" layout={!reduced}
              /* only when someone joins or leaves. Left to measure on every render,
                 a block that MOVED (the overlay's panel folding, the wall reflowing)
                 read as the people moving, and they sprang after it on their own */
              layoutDependency={accounts} className="hdl-person" aria-label={account.email} title={[account.provider && sources[account.provider]?.label, account.email].filter(Boolean).join(" · ")}
              aria-pressed={selected === account} onClick={() => {
                setSelectedKey(accountKey(account)); setRemoving(false); setError("");
              }}
              initial={reduced ? false : { opacity: 0, scale: .4 }}
              animate={{ opacity: 1, scale: 1 }}
              exit={{ opacity: 0, scale: reduced ? 1 : .4 }}
              transition={reduced ? { duration: 0 } : { type: "spring", stiffness: 500, damping: 18 }}>
              <span className="hdl-orb"><GradientAvatar seed={account.email} size={38} radius={0}
                colors={leaf} /></span>
              <span className="hdl-name"><b>{account.name}</b><small>{account.email}</small></span>
              <span className="hdl-source">{account.provider && sources[account.provider]?.label}</span>
            </motion.button>)}
          </AnimatePresence>
        </div>
      )}
      {removing && selected ? <div className="hdl-confirm">
        <p>{selected.email}</p>
        <div className="hdl-keys">
          <button className="action" disabled={pending} onClick={() => setRemoving(false)}>取消</button>
          <button className="action danger" disabled={pending} onClick={() =>
            void update(current => current.filter(account => accountKey(account) !== accountKey(selected)))}>移除记录</button>
        </div>
      </div> : selected && <div className="hdl-keys">
        <button className="text-action" aria-label="移除所选账户记录"
          onClick={() => { setRemoving(true); setError(""); }}><Trash2 size={15}/>移除记录</button>
      </div>}
    </>}
    {error && <p role="alert" className="hdl-error">{error}</p>}
  </section>;
}
