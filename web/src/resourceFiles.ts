// This virtual entry identifies the source of an offline export's public contracts.
export const contractsView = "cases.json#resource_contracts"

export function isResourceView(file: string | undefined) {
  return file === "resources.yaml" || file === contractsView
}
