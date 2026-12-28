import { z } from 'zod';
import { DriverKindSchema } from '@wb/contracts/capabilities';

export const LaunchCommandSchema = z
  .object({
    program: z.string().min(1),
    args: z.array(z.string()).default([]),
  })
  .strict();

export const InstanceConfigSchema = z
  .object({
    id: z.string().min(1),
    driverKind: DriverKindSchema,
    command: LaunchCommandSchema,
    envAllowlist: z.array(z.string().min(1)).optional(),
    env: z.record(z.string(), z.string()).optional(),
    secretRefs: z.record(z.string().min(1), z.string().min(1)).optional(),
    profileDir: z.string().min(1).optional(),
    versionConstraint: z.string().min(1).optional(),
  })
  .strict();

export type InstanceConfig = z.infer<typeof InstanceConfigSchema>;

function quoteForWindowsCmd(arg: string): string {
  if (arg.length > 0 && !/[\s"&|<>^()%!]/.test(arg)) return arg;
  return `"${arg.replace(/"/g, '\\"')}"`;
}

export function resolveSpawnCommand(
  command: { program: string; args: string[] },
  platform: NodeJS.Platform = process.platform
): { program: string; args: string[] } {
  const { program, args } = command;
  if (platform === 'win32') {
    const isCmdOrBat = /\.(cmd|bat)$/i.test(program);
    const needsShim = isCmdOrBat || !/\.(exe|com)$/i.test(program);
    if (needsShim) {
      const comSpec = process.env.ComSpec || 'cmd.exe';
      const fullCmd = [quoteForWindowsCmd(program), ...args.map(quoteForWindowsCmd)].join(' ');
      return { program: comSpec, args: ['/d', '/s', '/c', fullCmd] };
    }
  }
  return { program, args: [...args] };
}
