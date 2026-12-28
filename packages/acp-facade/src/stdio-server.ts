import { StringDecoder } from 'node:string_decoder';
import { once } from 'node:events';
import { pathToFileURL } from 'node:url';
import type { Readable, Writable } from 'node:stream';
import { AcpFacadeServer } from './server.js';
import type { AcpFacadeServerOptions } from './server.js';
import type { FacadeLogger } from './server.js';

export interface AcpFacadeStdioServerOptions extends AcpFacadeServerOptions {
  input?: Readable;
  output?: Writable;
}

async function writeLine(output: Writable, line: string): Promise<void> {
  if (output.destroyed || !output.writable) return;
  const text = line.endsWith('\n') ? line : `${line}\n`;
  if (output.write(text, 'utf8')) return;
  await once(output, 'drain').catch(() => undefined);
}

export class AcpFacadeStdioServer {
  readonly server: AcpFacadeServer;
  readonly closed: Promise<void>;
  private readonly input: Readable;
  private readonly output: Writable;
  private readonly logger: FacadeLogger | undefined;
  private readonly decoder = new StringDecoder('utf8');
  private buffer = '';
  private started = false;
  private closing = false;
  private writeChain: Promise<void> = Promise.resolve();
  private readonly inFlight = new Set<Promise<void>>();
  private resolveClosed!: () => void;
  private closeOncePromise: Promise<void> | null = null;

  constructor(options: AcpFacadeStdioServerOptions = {}) {
    this.input = options.input ?? process.stdin;
    this.output = options.output ?? process.stdout;
    this.logger = options.logger;
    const serverOpts: AcpFacadeServerOptions = {
      ...(options.connectionId !== undefined ? { connectionId: options.connectionId } : {}),
      ...(options.backend !== undefined ? { backend: options.backend } : {}),
      ...(options.handlers !== undefined ? { handlers: options.handlers } : {}),
      ...(options.caps !== undefined ? { caps: options.caps } : {}),
      ...(options.env !== undefined ? { env: options.env } : {}),
      ...(options.logger !== undefined ? { logger: options.logger } : {}),
      ...(options.onCloseHook !== undefined ? { onCloseHook: options.onCloseHook } : {}),
    };
    this.server = new AcpFacadeServer(serverOpts);
    this.closed = new Promise<void>((resolve) => {
      this.resolveClosed = resolve;
    });
  }

  get connection() {
    return this.server.connection;
  }

  start(): this {
    if (this.started) return this;
    this.started = true;
    this.input.on('data', this.onData);
    this.input.once('end', this.onEnd);
    this.input.once('close', this.onStreamClose);
    this.input.once('error', this.onInputError);
    return this;
  }

  private readonly onData = (chunk: Buffer | string): void => {
    if (this.closing) return;
    this.buffer += Buffer.isBuffer(chunk) ? this.decoder.write(chunk) : chunk;
    let nl: number;
    while ((nl = this.buffer.indexOf('\n')) !== -1) {
      const line = this.buffer.slice(0, nl).replace(/\r$/, '');
      this.buffer = this.buffer.slice(nl + 1);
      this.enqueueLine(line);
    }
  };

  private readonly onEnd = (): void => {
    this.buffer += this.decoder.end();
    const tail = this.buffer;
    this.buffer = '';
    if (tail.trim().length > 0) this.enqueueLine(tail);
    void this.close('stdin_eof');
  };

  private readonly onStreamClose = (): void => {
    void this.close('stream_close');
  };

  private readonly onInputError = (err: unknown): void => {
    this.logger?.error('stdin error', { message: err instanceof Error ? err.message : String(err) });
    void this.close('stdin_error');
  };

  private dispatchChain: Promise<void> = Promise.resolve();

  private enqueueLine(line: string): void {
    if (line.trim().length === 0) return;
    const run = this.dispatchChain.then(() => this.processAndWriteLine(line));
    this.dispatchChain = run.catch(() => undefined);
    const task = run
      .catch((err: unknown) => {
        this.logger?.error('line processing failed', { message: err instanceof Error ? err.message : String(err) });
      })
      .finally(() => {
        this.inFlight.delete(task);
      });
    this.inFlight.add(task);
  }

  private async processAndWriteLine(line: string): Promise<void> {
    const responseLine = await this.server.handleRawLine(line);
    if (responseLine !== null) {
      this.writeChain = this.writeChain.then(() => writeLine(this.output, responseLine));
      await this.writeChain;
    }
  }

  close(reason = 'server_closed'): Promise<void> {
    if (this.closeOncePromise) return this.closeOncePromise;
    this.closeOncePromise = (async () => {
      this.closing = true;
      this.input.off('data', this.onData);
      this.input.off('end', this.onEnd);
      this.input.off('close', this.onStreamClose);
      this.input.off('error', this.onInputError);

      await Promise.allSettled(this.inFlight);
      await this.writeChain.catch(() => undefined);
      await this.server.close(reason);
      this.resolveClosed();
    })();
    return this.closeOncePromise;
  }

  async dispose(): Promise<void> {
    await this.close('dispose');
  }
}

export function startAcpFacadeStdioServer(options: AcpFacadeStdioServerOptions = {}): AcpFacadeStdioServer {
  return new AcpFacadeStdioServer(options).start();
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const s = startAcpFacadeStdioServer();
  void s.closed.then(() => {
    process.exitCode = 0;
  });
}
