import type { Node } from '@stencil-hq/tern';
import {
  HEAD_TITLE_SPAN,
  buildChangeSetTable,
  buildEvidenceTable,
  buildGatesTable,
  buildMissionTabs,
  buildRepoDetailKv,
  buildReposTable,
  buildSummaryStats,
  isMissionTab,
} from './mission-view-model.js';
import type { MissionTab, MissionViewInput } from './mission-view-model.js';

export type { MissionTab, MissionViewInput } from './mission-view-model.js';

export interface MissionPaneHandlers {
  onSelectTab?: ((tab: MissionTab) => void) | undefined;
  onSelectTask?: ((taskId: string) => void) | undefined;
  onSelectRepo?: ((repoId: string) => void) | undefined;
  onResolveGate?: ((gateId: string, choiceId: string) => void) | undefined;
  onAction?: ((action: string, payload?: unknown) => void) | undefined;
}

const EVIDENCE_SCOPE_NOTE = 'Evidence 严格绑定各仓当前 treeHash：代码变更后旧证据自动标记 stale，跨仓只共享 ChangeSet 链接矩阵而不混用门禁证据。';

function renderTabBar(input: MissionViewInput, handlers: MissionPaneHandlers) {
  return (
    <tabs
      key="mission-tabs"
      variant="underline"
      items={buildMissionTabs(input)}
      active={input.activeTab}
      onChange={(ev) => {
        const v = String(ev.value ?? ev.item ?? ev.name ?? '');
        if (isMissionTab(v)) handlers.onSelectTab?.(v);
      }}
    />
  );
}

function renderHeadRow(input: MissionViewInput, handlers: MissionPaneHandlers) {
  const badgeTone = input.error ? 'error' : input.loading ? 'pending' : 'accent';
  const badgeText = input.error ? 'error' : input.loading ? 'loading' : input.summary.running > 0 ? 'running' : 'idle';
  return (
    <row key="mission-head" justify="between" align="center" gap="sm">
      <text key="mission-head-title" spans={[HEAD_TITLE_SPAN, { t: '  Workbench 原生任务与多仓工作台', s: 'muted' }]} />
      <row key="mission-head-right" gap="sm" align="center">
        <badge key="mission-status-badge" text={badgeText} tone={badgeTone} />
        <button
          key="mission-refresh-btn"
          variant="quiet"
          size="sm"
          icon="restart"
          onClick={() => {
            handlers.onAction?.('refresh');
          }}
        >
          刷新
        </button>
      </row>
    </row>
  );
}

function renderLoading() {
  return (
    <col key="mission-loading-view" gap="md">
      <skeleton key="mission-skeleton" shape="rows" rows={5} />
    </col>
  );
}

function renderError(input: MissionViewInput, handlers: MissionPaneHandlers) {
  return (
    <card key="mission-error-card" tone="error" head="Mission Control 加载失败" icon="error">
      <md key="mission-error-text" text={input.error ?? '未知错误'} />
      <button
        key="mission-retry-btn"
        variant="primary"
        onClick={() => {
          handlers.onAction?.('retry');
        }}
      >
        重试加载
      </button>
    </card>
  );
}

function renderOverview(input: MissionViewInput, handlers: MissionPaneHandlers) {
  if (!input.selectedTask && input.repos.length === 0 && input.gates.length === 0) {
    return renderEmpty('overview', '暂无任务与工作区数据', '发送一个任务后，这里会显示任务状态、多仓隔离与验证证据。', handlers);
  }
  const selected = input.selectedTask;
  const gateRate = input.evidence.length > 0
    ? input.evidence.filter((e) => !e.stale && /pass/i.test(e.verdict)).length / input.evidence.length
    : 1;

  return (
    <col key="overview-body" gap="md">
      {selected ? (
        <card key="ov-task-card" head={selected.title} meta={selected.workspaceModeText} icon="task">
          <kv
            key="ov-task-kv"
            items={[
              { k: '任务 ID', v: selected.id },
              { k: '工作区模式', v: selected.workspaceModeText },
              { k: 'TreeHash / 复合指纹', v: selected.compositeOrTreeHash },
            ]}
          />
          <tool
            key="ov-worker-tool"
            name="task.status"
            title={selected.title}
            targetKind="text"
            status={input.summary.running > 0 ? 'running' : 'done'}
            note={selected.compositeOrTreeHash}
          />
        </card>
      ) : (
        <card key="ov-workspace-card" head="工作台总览" icon="compass">
          <md key="ov-workspace-md" text="选择任务查看工作区指纹、运行状态与绑定的验证证据。" />
          <tool
            key="ov-worker-tool"
            name="workbench.dispatch"
            title="自主编排调度"
            targetKind="text"
            status="running"
            note={`运行中 ${input.summary.running} · 待审批 ${input.summary.pendingGates}`}
          />
        </card>
      )}

      <meter key="ov-evidence-meter" value={gateRate} label="绑定证据健康度" total={input.summary.passRateText} />

      <card key="ov-gates-card" head="待办与仓库概览" meta="点击表格行查看详情" icon="table">
        <table
          key="ov-summary-table"
          cols={input.repos.length > 0 ? buildReposTable(input).cols : buildGatesTable(input).cols}
          rows={input.repos.length > 0 ? buildReposTable(input).rows.slice(0, 8) : buildGatesTable(input).rows.slice(0, 8)}
          selectable
          onSelect={(ev) => {
            if (input.repos.length > 0) {
              handlers.onSelectRepo?.(ev.item);
              handlers.onSelectTask?.(ev.item);
            }
          }}
        />
      </card>
    </col>
  );
}

function renderRepos(input: MissionViewInput, handlers: MissionPaneHandlers) {
  if (input.repos.length === 0) {
    return renderEmpty('repos', '未绑定仓库', '当前任务尚未绑定任何 Git 仓库。绑定仓库后这里会展示每个仓的隔离模式与 treeHash。', handlers);
  }
  const selected = input.repos.find((r) => r.repoId === input.selectedRepoId) ?? input.repos[0]!;
  const t = buildReposTable(input);
  return (
    <col key="repos-body" gap="md">
      <table
        key="repos-table"
        cols={t.cols}
        rows={t.rows}
        selectable
        selected={input.selectedRepoId ?? selected.repoId}
        onSelect={(ev) => {
          handlers.onSelectRepo?.(ev.item);
        }}
      />
      <card key="repo-detail-card" head={selected.relPath} meta={`mode: ${selected.mode} · branch: ${selected.branchText}`} icon="folder">
        <kv key="repo-detail-kv" items={buildRepoDetailKv(selected).map((kv) => ({ k: kv.k, v: kv.v }))} />
        <md key="repo-evidence-note" text={EVIDENCE_SCOPE_NOTE} />
      </card>
    </col>
  );
}

function renderGates(input: MissionViewInput, handlers: MissionPaneHandlers) {
  if (input.gates.length === 0) {
    return renderEmpty('gates', '没有待处理的 Gate', '当前没有等待人工裁决的权限或方案审批。所有符合自治策略的动作都已自动放行。', handlers);
  }
  const openGate = input.gates.find((g) => g.status === 'open') ?? input.gates[0]!;
  const t = buildGatesTable(input);
  return (
    <col key="gates-body" gap="md">
      <table key="gates-table" cols={t.cols} rows={t.rows} selectable />
      <card key="gate-detail-card" head={openGate.title} meta={`风险级别 ${openGate.risk} · 状态 ${openGate.status}`} tone={openGate.risk === 'high' ? 'warning' : 'accent'}>
        <md key="gate-summary" text={openGate.summary} />
        <tool
          key="gate-tool-card"
          name={`gate.${openGate.id}`}
          title={openGate.title}
          targetKind="text"
          status="ask"
          note={openGate.summary}
        />
        <buttons key="gate-choices" label="审批选项">
          {openGate.choices.map((c, idx) => (
            <button
              key={`gate-choice-${c.id}`}
              variant={idx === 0 ? 'primary' : 'default'}
              onClick={() => {
                handlers.onResolveGate?.(openGate.id, c.id);
              }}
            >
              {c.label}
            </button>
          ))}
        </buttons>
      </card>
    </col>
  );
}

function renderEvidence(input: MissionViewInput, handlers: MissionPaneHandlers) {
  if (input.evidence.length === 0) {
    return renderEmpty('evidence', '暂无验证证据', '运行构建、单测或模拟器 UI 验证后会在这里生成绑定 treeHash 的证据与截图。', handlers);
  }
  const t = buildEvidenceTable(input);
  return (
    <col key="evidence-body" gap="md">
      <table
        key="evidence-table"
        cols={t.cols}
        rows={t.rows}
        selectable
        onSelect={(ev) => {
          handlers.onAction?.('inspect_evidence', ev.item);
        }}
      />
      <card key="evidence-policy-card" head="treeHash 证据门禁" meta="stale 证据不计入通过判定" icon="shield">
        <md key="evidence-policy-md" text="任何代码改动都会改变 Git tree OID，旧 treeHash 上的 pass 证据将自动标记为 stale 并需重跑验证。" />
      </card>
    </col>
  );
}

function renderChangeSet(input: MissionViewInput, handlers: MissionPaneHandlers) {
  const cs = buildChangeSetTable(input);
  if (!input.changeSet) {
    return renderEmpty('changeset', '暂无跨仓 ChangeSet', '多仓任务产生代码改动后会按 hasChanges 仓自动创建 Draft MR 并在这里生成跨仓关联链接矩阵。', handlers);
  }
  return (
    <col key="changeset-body" gap="md">
      <table
        key="changeset-table"
        cols={cs.cols}
        rows={cs.rows}
        selectable
        onSelect={(ev) => {
          handlers.onAction?.('open_mr', ev.item);
        }}
      />
      {cs.unchangedNote ? <text key="changeset-unchanged-note" text={cs.unchangedNote} /> : null}
      <card
        key="changeset-finish-card"
        tone={cs.allCiGreen ? 'success' : 'info'}
        head="交付终点（到 MR + CI 绿）"
        icon={cs.allCiGreen ? 'success' : 'git'}
      >
        <md key="changeset-finish-text" text={cs.finishText} />
        <md key="changeset-rule-text" text="Draft MR + CI 绿后等待人工 Merge，不自动合并。" />
      </card>
    </col>
  );
}

function renderEmpty(tab: MissionTab, title: string, reason: string, handlers: MissionPaneHandlers) {
  return (
    <col key={`${tab}-empty-wrap`} gap="md">
      <empty key={`${tab}-empty`} title={title} text={reason} variant="center" />
      <button
        key={`${tab}-empty-action`}
        variant="primary"
        onClick={() => {
          handlers.onAction?.(tab === 'gates' ? 'refresh' : 'new_task');
        }}
      >
        {tab === 'gates' ? '刷新状态' : '新建任务'}
      </button>
    </col>
  );
}

export function renderMissionPane(input: MissionViewInput, handlers: MissionPaneHandlers): Node {
  let body: Node;
  if (input.loading) {
    body = renderLoading() as unknown as Node;
  } else if (input.error) {
    body = renderError(input, handlers) as unknown as Node;
  } else {
    switch (input.activeTab) {
      case 'overview':
        body = renderOverview(input, handlers) as unknown as Node;
        break;
      case 'repos':
        body = renderRepos(input, handlers) as unknown as Node;
        break;
      case 'gates':
        body = renderGates(input, handlers) as unknown as Node;
        break;
      case 'evidence':
        body = renderEvidence(input, handlers) as unknown as Node;
        break;
      case 'changeset':
        body = renderChangeSet(input, handlers) as unknown as Node;
        break;
      default: {
        const exhaustive: never = input.activeTab;
        void exhaustive;
        body = renderOverview(input, handlers) as unknown as Node;
      }
    }
  }

  const root = (
    <col key="wb-mission-pane-root" gap="md">
      {renderHeadRow(input, handlers)}
      <stats key="mission-stats" items={buildSummaryStats(input)} />
      {renderTabBar(input, handlers)}
      {body}
    </col>
  );
  return root as unknown as Node;
}
