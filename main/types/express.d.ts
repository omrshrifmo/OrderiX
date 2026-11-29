import 'express';

declare global {
  namespace Express {
    export interface AuthenticatedUser {
      userId: string;
      id?: string | number;
      email?: string;
      name?: string;
      username?: string;
      role: string;
      permissions?: string[];
      branchId?: string | number;
      type?: string;
      station_id?: number | string | null;
      station_ids?: Array<number | string>;
      kdsStationId?: number | string | null;
      [key: string]: unknown;
    }

    export interface Request {
      user?: AuthenticatedUser;
      userId?: string;
    }
  }
}
