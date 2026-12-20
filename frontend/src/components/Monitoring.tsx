import { useState } from "react";
import { motion, useReducedMotion } from "framer-motion";
import { ArrowDownLeft, ArrowUpRight, Coins, Search, X } from "lucide-react";
import { CopyButton, Feedback, Heading, ViewSwitch, credits, type PanelProps } from "./GatewayControls";
import { useGateway } from "./useGateway";

const outcomes: Record<string, string> = { completed: "已完成", failed: "失败", cancelled: "已取消" };
const protocols: Record<string, string> = { responses: "Responses", messages: "Messages" };

const advice: Record<string, string> = {
  upstream_auth: "上游鉴权失败，请更新该账户令牌并核对权限。",
  rate_limited: "上游限流，账户将冷却 30 秒。可检查其他账户是否可用。",
  timeout: "上游响应超时，请检查网络连接，稍后重试。",
  unavailable: "上游暂不可用，请检查端点和服务状态。",
  rejected: "上游拒绝请求，请检查模型权限和请求参数。",
  interrupted: "上游连接中断，请检查网络和响应是否完整。",
  protocol: "上游响应格式异常，请核对生成端点与协议。",
};

export function LogsPanel({ navigate, outcome }: PanelProps) {
  const { data, error, refresh, refreshing } = useGateway("logs");
  const [selectedId, setSelectedId] = useState<string>();
  const [filter, setFilter] = useState<string>(outcome ?? "");
  const [query, setQuery] = useState("");
  const rows = data?.requests.filter(row => (!filter || row.outcome === filter) &&
    [row.model, row.upstream_model, row.account_name, row.key_name, row.id].join(" ")
      .toLowerCase().includes(query.trim().toLowerCase()));
  const selected = rows?.find(row => row.id === selectedId) ?? rows?.[0];
  return <>
    <Heading title="请求日志" refresh={refresh} refreshing={refreshing}>
      <label className="search"><Search size={15}/>
        <input aria-label="搜索请求" placeholder="模型、账户、密钥或 ID" value={query}
          onChange={event => setQuery(event.target.value)}/>
        {query && <button aria-label="清空搜索" onClick={() => setQuery("")}><X size={15}/></button>}
      </label>
      <select className="filter" aria-label="按结果筛选" value={filter} onChange={event => setFilter(event.target.value)}>
        <option value="">全部结果</option>
        {Object.entries(outcomes).map(([value, label]) => <option key={value} value={value}>{label}</option>)}
      </select>
    </Heading>
    {!data ? <Feedback error={error} navigate={navigate}/> : !selected ? <p className="feedback">暂无匹配的请求记录</p> :
      <div className="log-split">
        <section>
          <div className="log-row legend"><span>结束时间</span><span>协议</span><span>耗时</span></div>
          <div className="log-rows" role="group" aria-label="请求日志" onKeyDown={event => {
            if (!(event.target instanceof HTMLButtonElement)) return;
            if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
            event.preventDefault();
            const sibling = event.key === "ArrowDown" ? event.target.nextElementSibling : event.target.previousElementSibling;
            if (sibling instanceof HTMLButtonElement) { sibling.focus(); sibling.click(); }
          }}>
            {rows?.map(row => <button key={row.id} className="log-row" aria-pressed={selected.id === row.id}
              tabIndex={selected.id === row.id ? 0 : -1} onClick={() => setSelectedId(row.id)}>
              <span><i data-outcome={row.outcome} aria-label={outcomes[row.outcome]} role="img" />
                {row.finished_at_ms ? new Date(row.finished_at_ms).toLocaleTimeString("zh-CN", {hour12:false}) : "—"}</span>
              <span>{protocols[row.protocol] ?? row.protocol}</span><span>{row.duration_ms} ms</span>
            </button>)}
          </div>
        </section>
        <section className="log-detail" key={selected.id}>
          <h3>请求详情</h3>
          <dl>
            <div><dt>结果</dt><dd data-outcome={selected.outcome}>{outcomes[selected.outcome] ?? selected.outcome}</dd></div>
            <div><dt>账户</dt><dd>{selected.account_name ?? "—"}</dd></div>
            <div><dt>密钥</dt><dd>{selected.key_name ?? "—"}</dd></div>
            <div><dt>模型</dt><dd>{selected.model}</dd></div>
            {selected.upstream_model && selected.upstream_model !== selected.model &&
              <div><dt>上游模型</dt><dd>{selected.upstream_model}</dd></div>}
            <div><dt>输入 / 输出</dt><dd>{selected.input_tokens?.toLocaleString() ?? "—"} / {selected.output_tokens?.toLocaleString() ?? "—"}</dd></div>
            <div><dt>已用额度</dt><dd>{credits(selected.credits)}</dd></div>
          </dl>
          {selected.failure_reason && <p className="failure">{advice[selected.failure_reason] ?? "请求失败，请检查上游配置。"}
            {["upstream_auth", "rate_limited"].includes(selected.failure_reason) &&
              <button className="link-button" onClick={() => navigate("you")}>查看账户</button>}
          </p>}
          <div className="request-id"><code>{selected.id}</code>
            <CopyButton compact text={selected.id} label="复制请求 ID" /></div>
        </section>
      </div>}
  </>;
}

type Dimension = "model" | "account" | "key";

function Breakdown({ navigate }: PanelProps) {
  const { data, error, refresh, refreshing } = useGateway("logs");
  const [group, setGroup] = useState<Dimension>("model");
  const byGroup = new Map<string, {
    label: string; requests: number; failed: number; totalMs: number; credit?: number;
  }>();
  for (const row of data?.requests ?? []) {
    const label = (group === "model" ? row.model : group === "account" ? row.account_name : row.key_name) ?? "—";
    const id = (group === "model" ? row.model : group === "account" ? row.account_id : row.key_id) ?? label;
    const stats = byGroup.get(id) ?? { label, requests: 0, failed: 0, totalMs: 0 };
    stats.requests++;
    stats.totalMs += row.duration_ms;
    if (row.outcome === "failed") stats.failed++;
    if (row.credits != null) stats.credit = (stats.credit ?? 0) + row.credits;
    byGroup.set(id, stats);
  }
  return <>
    <Heading title="最近请求" refresh={refresh} refreshing={refreshing}>
      <select className="filter" aria-label="汇总维度" value={group} onChange={event => setGroup(event.target.value as Dimension)}>
        <option value="model">按模型</option>
        <option value="account">按账户</option>
        <option value="key">按密钥</option>
      </select>
    </Heading>
    {!data ? <Feedback error={error} navigate={navigate}/> : !data.requests.length ?
      <p className="feedback">收到请求后可在这里查看分组统计</p> : <>
      <p className="note">最近 {data.requests.length} 笔已结束的请求，最多 100 笔。额度仅汇总上游已报告值。</p>
      <table className="groups-table" key={group}>
        <thead><tr><th>名称</th><th>请求</th><th>失败</th><th>平均耗时</th><th>额度</th></tr></thead>
        <tbody>{[...byGroup].sort((a,b) => b[1].requests - a[1].requests).map(([id, item]) =>
          <tr key={id}><td>{item.label}</td><td>{item.requests}</td><td>{item.failed}</td>
            <td>{Math.round(item.totalMs / item.requests)} ms</td><td>{credits(item.credit)}</td>
          </tr>)}</tbody>
      </table>
    </>}
  </>;
}

export function UsagePanel({ navigate }: PanelProps) {
  const [detail, setDetail] = useState(false);
  return <>
    <ViewSwitch label="统计范围" views={["运行概览", "分组分析"]} second={detail} change={setDetail}/>
    {detail ? <Breakdown navigate={navigate}/> : <Totals navigate={navigate}/>}
  </>;
}

function Totals({ navigate }: PanelProps) {
  const { data, error, refresh, refreshing } = useGateway("usage");
  const reduced = useReducedMotion();
  const outcomesList = ["completed", "failed", "cancelled"] as const;
  return <>
    <Heading title="请求用量" refresh={refresh} refreshing={refreshing}/>
    {!data ? <Feedback error={error} navigate={navigate}/> : <div className="usage">
      <div className="usage-total"><span>本次运行累计请求</span><strong>{data.requests.toLocaleString()}</strong></div>
      <div className="usage-bar" aria-hidden="true">{outcomesList.map(key =>
        <motion.i key={key} data-outcome={key} initial={reduced ? false : { width: 0 }}
          animate={{ width: (data.requests ? data[key] / data.requests * 100 : 0) + "%" }}
          transition={{ duration: reduced ? 0 : .45 }} />)}</div>
      <dl className="usage-legend">{outcomesList.map(key => <div key={key}>
        <dt><i data-outcome={key}/>{outcomes[key]}</dt><dd>{data[key].toLocaleString()}</dd>
      </div>)}</dl>
      <div className="token-pair">
        <section>
          <h3><ArrowDownLeft size={17}/>输入 Token</h3>
          <strong>{data.input_reports ? data.input_tokens.toLocaleString() : "—"}</strong>
          <small>上游已报告 {data.input_reports} 笔</small>
        </section>
        <section>
          <h3><ArrowUpRight size={17}/>输出 Token</h3>
          <strong>{data.output_reports ? data.output_tokens.toLocaleString() : "—"}</strong>
          <small>上游已报告 {data.output_reports} 笔</small>
        </section>
        <section>
          <h3><Coins size={17}/>已用额度</h3>
          <strong>{credits(data.credits)}</strong>
          <small>上游已报告 {data.credit_reports ?? 0} 笔</small>
        </section>
      </div>
      {data.failed > 0 && <button className="text-action usage-failures"
        onClick={() => navigate("logs", { outcome: "failed" })}>查看 {data.failed} 笔失败请求的近期记录<ArrowUpRight size={14}/></button>}
    </div>}
  </>;
}
