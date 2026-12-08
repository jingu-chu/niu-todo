const { DatabaseSync } = require('node:sqlite');

const defaultPlan = { frequency: 'off', day: 1, time: '18:00', savedAt: 0, lastSlot: 0 };
const emptyData = { version: 1, tasks: [], links: [], notes: [] };
const maxDataBytes = 6 * 1024 * 1024;
const alertFields = [
  { stamp: 'warnedDue', time: 'due', lead: 15, label: '即将截止' },
  { stamp: 'warnedRemind', time: 'remind', lead: 15, label: '提醒时间临近' },
  { stamp: 'fired', time: 'remind', lead: 0, label: '待办提醒' }
];

function safeUrl(value) {
  if (typeof value !== 'string' || value.length > 2048 || !/^https?:\/\//i.test(value)) return false;
  try {
    const url = new URL(value);
    return Boolean(url.hostname && !url.username && !url.password);
  } catch {
    return false;
  }
}

function validTime(value) {
  return typeof value === 'string' && /^(?:[01]\d|2[0-3]):[0-5]\d$/.test(value);
}

function validDate(value) {
  return value === '' || (typeof value === 'string' && /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/.test(value)
    && Number.isFinite(Date.parse(value)));
}

function normalizeData(data) {
  if (!data || data.version !== 1 || !Array.isArray(data.tasks) || !Array.isArray(data.links)
    || (data.notes !== undefined && !Array.isArray(data.notes))) {
    throw new Error('无法识别备份格式。');
  }
  const normalizeItems = (items, normalize) => {
    const seen = new Set();
    return items.map(item => {
      if (!item || typeof item.id !== 'string' || !item.id || item.id.length > 128 || seen.has(item.id)
        || typeof item.name !== 'string' || !item.name.trim() || item.name.length > 100) {
        throw new Error('备份含有无效或重复的数据。');
      }
      seen.add(item.id);
      return { id: item.id, name: item.name.trim(), ...normalize(item) };
    });
  };
  const tasks = normalizeItems(data.tasks, task => {
    const details = task.details ?? '';
    const detailsHtml = task.detailsHtml ?? '';
    if (typeof details !== 'string' || details.length > 4000 || typeof detailsHtml !== 'string' || detailsHtml.length > 48000
      || !validDate(task.due) || !validDate(task.remind)
      || typeof task.done !== 'boolean' || (task.fired !== null && task.fired !== task.remind)) {
      throw new Error('备份中有无效的待办。');
    }
    const priority = task.priority ?? 'normal';
    if (!['normal', 'high', 'urgent'].includes(priority)) throw new Error('备份中有无效的紧急程度。');
    const stamps = {};
    for (const { stamp, time } of alertFields) {
      if (task[stamp] != null && task[stamp] !== task[time]) throw new Error('备份中有无效的提醒记录。');
      stamps[stamp] = task[stamp] ?? null;
    }
    if (task.noteId !== undefined && (typeof task.noteId !== 'string' || !task.noteId || task.noteId.length > 128)) {
      throw new Error('备份中有无效的笔记关联。');
    }
    if (task.noteExcerpt !== undefined && (!task.noteId || typeof task.noteExcerpt !== 'string'
      || !task.noteExcerpt.trim() || task.noteExcerpt.length > 4000)) {
      throw new Error('备份中有无效的待办选区。');
    }
    return { details, detailsHtml, priority, due: task.due, remind: task.remind, done: task.done, ...stamps,
      ...(task.noteId ? { noteId: task.noteId } : {}),
      ...(task.noteExcerpt ? { noteExcerpt: task.noteExcerpt } : {}) };
  });
  const links = normalizeItems(data.links, link => {
    if (link.url !== '' && !safeUrl(link.url)) throw new Error('备份中有无效的应用地址。');
    const logo = link.logo;
    if (logo !== undefined && logo !== '' && (typeof logo !== 'string' || logo.length > 32000
      || !/^data:image\/webp;base64,[A-Za-z0-9+/]+={0,2}$/.test(logo))) {
      throw new Error('备份中有无效的应用 Logo。');
    }
    return { url: link.url, ...(logo ? { logo } : {}) };
  });
  const notes = normalizeItems(data.notes ?? [], note => {
    if (typeof note.body !== 'string' || note.body.length > 4000 || !Number.isSafeInteger(note.modifiedAt) || note.modifiedAt < 0) {
      throw new Error('备份中有无效的笔记。');
    }
    if (note.bodyHtml !== undefined && (typeof note.bodyHtml !== 'string' || note.bodyHtml.length > 48000)) {
      throw new Error('备份中有无效的笔记格式。');
    }
    return { body: note.body, modifiedAt: note.modifiedAt, ...(note.bodyHtml ? { bodyHtml: note.bodyHtml } : {}) };
  });
  const normalized = { version: 1, tasks, links, notes };
  if (Buffer.byteLength(JSON.stringify(normalized)) > maxDataBytes) throw new Error('工作台数据超过 6 MB。');
  return normalized;
}

function latestSlot(plan, now) {
  const [hour, minute] = plan.time.split(':').map(Number);
  const scheduled = new Date(now);
  scheduled.setHours(hour, minute, 0, 0);
  if (plan.frequency === 'weekly') scheduled.setDate(scheduled.getDate() - (now.getDay() - plan.day + 7) % 7);
  if (scheduled > now) scheduled.setDate(scheduled.getDate() - (plan.frequency === 'weekly' ? 7 : 1));
  return scheduled.getTime();
}

class WorkbenchStore {
  constructor(filename) {
    this.db = new DatabaseSync(filename);
    this.db.exec(`
      PRAGMA journal_mode = WAL;
      CREATE TABLE IF NOT EXISTS state (key TEXT PRIMARY KEY, value TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS backups (
        id INTEGER PRIMARY KEY, at INTEGER NOT NULL, automatic INTEGER NOT NULL, value TEXT NOT NULL
      );
    `);
    this.readState = this.db.prepare('SELECT value FROM state WHERE key = ?');
    this.writeState = this.db.prepare('INSERT INTO state (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value');
    this.data = this.read('workbench', emptyData);
    this.plan = this.read('plan', defaultPlan);
  }

  read(key, fallback) {
    const result = this.readState.get(key);
    return result ? JSON.parse(result.value) : structuredClone(fallback);
  }

  saveData(incoming, { restore = false, markFired = false } = {}) {
    const next = normalizeData(incoming);
    if (!restore && !markFired) {
      const previous = new Map(this.data.tasks.map(task => [task.id, task]));
      for (const task of next.tasks) {
        const saved = previous.get(task.id);
        for (const { stamp, time } of alertFields) task[stamp] = saved?.[time] === task[time] ? saved[stamp] ?? null : null;
      }
    }
    this.writeState.run('workbench', JSON.stringify(next));
    this.data = next;
    return next;
  }

  setPlan({ frequency, day, time }) {
    if (!['off', 'daily', 'weekly'].includes(frequency) || !Number.isInteger(day) || day < 0 || day > 6 || !validTime(time)) {
      throw new Error('请选择有效的备份频率和时间。');
    }
    if (frequency === this.plan.frequency && day === this.plan.day && time === this.plan.time) return;
    const plan = { frequency, day, time, savedAt: Date.now(), lastSlot: 0 };
    this.writeState.run('plan', JSON.stringify(plan));
    this.plan = plan;
  }

  backupState() {
    const rows = this.db.prepare('SELECT at, automatic, value FROM backups ORDER BY id DESC').all();
    return { plan: this.plan, history: rows.map(row => ({ at: row.at, auto: Boolean(row.automatic), data: JSON.parse(row.value) })) };
  }

  createBackup(slot = 0) {
    const nextPlan = slot ? { ...this.plan, lastSlot: slot } : this.plan;
    this.db.exec('BEGIN IMMEDIATE');
    try {
      this.db.prepare('INSERT INTO backups (at, automatic, value) VALUES (?, ?, ?)').run(Date.now(), Number(Boolean(slot)), JSON.stringify(this.data));
      this.db.exec('DELETE FROM backups WHERE id NOT IN (SELECT id FROM backups ORDER BY id DESC LIMIT 5)');
      if (slot) this.writeState.run('plan', JSON.stringify(nextPlan));
      this.db.exec('COMMIT');
    } catch (error) {
      this.db.exec('ROLLBACK');
      throw error;
    }
    this.plan = nextPlan;
  }

  checkBackup(now = new Date()) {
    if (this.plan.frequency === 'off') return false;
    const slot = latestSlot(this.plan, now);
    if (slot <= this.plan.savedAt || slot <= this.plan.lastSlot) return false;
    this.createBackup(slot);
    return true;
  }

  due(now = Date.now()) {
    return this.data.tasks.flatMap(task => {
      if (task.done) return [];
      const notices = alertFields.flatMap(rule => {
        const value = task[rule.time];
        const target = Date.parse(value);
        if (!value || task[rule.stamp] === value || !Number.isFinite(target)
          || now < target - rule.lead * 60000 || (rule.lead && now >= target)) return [];
        return [{ ...rule, value }];
      });
      return notices.length ? [{ id: task.id, name: task.name, notices }] : [];
    });
  }

  recordReminders(shown) {
    const byId = new Map(shown.map(task => [task.id, task.notices]));
    const tasks = this.data.tasks.map(task => {
      const notices = byId.get(task.id);
      if (!notices || task.done) return task;
      const next = { ...task };
      for (const { stamp, time, value } of notices) if (task[time] === value) next[stamp] = value;
      return next;
    });
    this.saveData({ ...this.data, tasks }, { markFired: true });
  }

  close() {
    this.db.close();
  }
}

module.exports = { WorkbenchStore, normalizeData, safeUrl, maxDataBytes };
