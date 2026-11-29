/** Shared SQLite row & error interfaces used to keep backend queries strictly typed. */

export type DynamicRecord = Record<string, unknown>;

export interface ErrorWithMeta {
  message?: string;
  code?: string;
  statusCode?: number;
  output?: { statusCode?: number };
}

export interface CountRow {
  cnt?: number;
  count?: number;
  total?: number;
}

export interface SettingValueRow {
  value?: string | null;
}

export interface PragmaTableInfoRow {
  cid: number;
  name: string;
  type: string;
  notnull: number;
  dflt_value: string | null;
  pk: number;
}

export interface PragmaIndexListRow {
  seq: number;
  name: string;
  unique: number;
  origin: string;
  partial: number;
}

export interface PragmaIndexInfoRow {
  seqno: number;
  cid: number;
  name: string | null;
}

export interface PragmaForeignKeyRow {
  id: number;
  seq: number;
  table: string;
  from: string;
  to: string;
  on_update: string;
  on_delete: string;
  match: string;
}

export interface SqliteRowBase {
  id: number | string;
  name?: string;
  status?: string;
  created_at?: string;
  updated_at?: string;
}

export function asErrorMeta(err: unknown): ErrorWithMeta {
  if (typeof err === 'object' && err !== null) {
    return err as ErrorWithMeta;
  }
  return { message: String(err) };
}
