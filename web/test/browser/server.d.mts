export interface StaticServer {
  readonly url: string;
  close(): Promise<void>;
}

export function startServer(): Promise<StaticServer>;
