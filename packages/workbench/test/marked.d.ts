/** Monaco's own copy of marked, which renders a hover's Markdown and ships no types: what its tests call. */
declare module "monaco-editor/base/common/marked/marked" {
  interface Token {
    readonly type: string;
    readonly raw: string;
  }

  export class Marked {
    lexer(markdown: string): Token[];
    walkTokens(tokens: Token[], visit: (token: Token) => void): unknown;
  }
}
