/** The worker of Monaco's JSON language, which ships no types: what its tests call. */
declare module "monaco-editor/languages/features/json/jsonWorker" {
  interface MirrorModel {
    readonly uri: { toString(): string };
    readonly version: number;
    getValue(): string;
  }

  export class JSONWorker {
    constructor(
      ctx: { getMirrorModels(): readonly MirrorModel[] },
      createData: {
        readonly languageId: string;
        readonly languageSettings: object;
        readonly enableSchemaRequest: boolean;
      },
    );
    doValidation(uri: string): Promise<{ readonly message: string }[]>;
    doHover(
      uri: string,
      position: { readonly line: number; readonly character: number },
    ): Promise<{ readonly contents: readonly string[] } | null>;
  }
}
