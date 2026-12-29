export const TOOLCHAIN_ERROR_CODES = {
  INVALID_INPUT: 'MTC_INVALID_INPUT',
  INVALID_GRADLE_TASK: 'MTC_INVALID_GRADLE_TASK',
  RESULT_BUNDLE_EXISTS: 'MTC_RESULT_BUNDLE_EXISTS',
  APP_BUNDLE_MISSING: 'MTC_APP_BUNDLE_MISSING',
  APP_BUNDLE_NOT_FRESH: 'MTC_APP_BUNDLE_NOT_FRESH',
  BUNDLE_ID_MISMATCH: 'MTC_BUNDLE_ID_MISMATCH',
  INFO_PLIST_INVALID: 'MTC_INFO_PLIST_INVALID',
  XCRESULT_PARSE_FAILED: 'MTC_XCRESULT_PARSE_FAILED',
  XCRESULT_EXPORT_FAILED: 'MTC_XCRESULT_EXPORT_FAILED',
  XCRESULT_HELP_UNSUPPORTED: 'MTC_XCRESULT_HELP_UNSUPPORTED',
  IPS_PARSE_FAILED: 'MTC_IPS_PARSE_FAILED',
  JUNIT_PARSE_FAILED: 'MTC_JUNIT_PARSE_FAILED',
  ADB_SERIAL_REQUIRED: 'MTC_ADB_SERIAL_REQUIRED',
  EXPECTED_ARTIFACT_MISSING: 'MTC_EXPECTED_ARTIFACT_MISSING',
} as const;

export type ToolchainErrorCode = (typeof TOOLCHAIN_ERROR_CODES)[keyof typeof TOOLCHAIN_ERROR_CODES];

export class MobileToolchainError extends Error {
  readonly code: ToolchainErrorCode;
  readonly reasonCode: string;
  readonly details: Record<string, unknown>;
  constructor(code: ToolchainErrorCode, message: string, details: Record<string, unknown> = {}) {
    super(message);
    this.name = 'MobileToolchainError';
    this.code = code;
    this.reasonCode = code;
    this.details = details;
  }
}
