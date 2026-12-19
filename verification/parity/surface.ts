// Run from the pinned checkout to use the same parser and path aliases as
// the original architecture tests. Never import the worker bootstrap here.
import {
  parse,
  resolvedPublicExports,
  sourceFiles,
  ts,
} from "@tools/source.ts";

const config = JSON.parse(await Deno.readTextFile("deno.json"));
const names = new Set<string>();
const entries = [];
for (const [entry, path] of Object.entries<string>(config.exports)) {
  const exported = await resolvedPublicExports(path.replace(/^\.\//, ""));
  for (const item of exported) names.add(item.name);
  entries.push({ entry, exported });
}

const declarations = [];
for (const path of await sourceFiles()) {
  const file = parse(path, await Deno.readTextFile(path));
  for (const node of file.statements) {
    if (
      !ts.canHaveModifiers(node) ||
      !ts.getModifiers(node)?.some((m) =>
        m.kind === ts.SyntaxKind.ExportKeyword
      )
    ) continue;
    if (ts.isVariableStatement(node)) {
      for (const d of node.declarationList.declarations) {
        const name = d.name.getText(file);
        if (names.has(name)) declarations.push({ name, path, members: [] });
      }
      continue;
    }
    if (
      !("name" in node) || !node.name || !ts.isIdentifier(node.name as ts.Node)
    ) {
      continue;
    }
    const name = (node.name as ts.Identifier).text;
    if (!names.has(name)) continue;
    const members = new Set<string>();
    function collect(child: ts.Node) {
      if (
        ts.isPropertySignature(child) || ts.isMethodSignature(child) ||
        ts.isPropertyDeclaration(child) || ts.isMethodDeclaration(child) ||
        ts.isGetAccessorDeclaration(child)
      ) {
        const key = child.name.getText(file);
        if (
          !key.startsWith("#") &&
          !ts.getModifiers(child)?.some((m) =>
            m.kind === ts.SyntaxKind.PrivateKeyword ||
            m.kind === ts.SyntaxKind.ProtectedKeyword
          )
        ) members.add(key);
        return;
      }
      if (
        ts.isInterfaceDeclaration(child) || ts.isClassDeclaration(child) ||
        ts.isTypeLiteralNode(child) || ts.isTypeAliasDeclaration(child) ||
        ts.isParenthesizedTypeNode(child) || ts.isIntersectionTypeNode(child) ||
        ts.isUnionTypeNode(child) || ts.isMappedTypeNode(child)
      ) {
        ts.forEachChild(child, collect);
      } else if (ts.isConditionalTypeNode(child)) {
        collect(child.trueType);
        collect(child.falseType);
      }
    }
    collect(node);
    declarations.push({ name, path, members: [...members].sort() });
  }
}
console.log(JSON.stringify({ entries, declarations }));
