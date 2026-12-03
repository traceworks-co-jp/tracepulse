export interface ProfileCandidate {
    id: string;
    name: string;
    source: string;
    status: "selected" | "lower_priority" | "overridden";
}

export interface ProfileSelection {
    id: string;
    name: string;
    source: string;
    generation: number;
    candidates: ProfileCandidate[];
}

export function profileSource(source: string): string {
    const ja = localStorage.getItem("tracepulse-lang") === "ja";
    const labels: Record<string, [string, string]> = {
        bundled: ["Built-in preset", "同梱プリセット"],
        database: ["User override", "カスタム編集済み"],
        byo: ["External TOML", "外部 TOML"],
        file: ["Original template", "元のテンプレート"],
    };
    return labels[source]?.[ja ? 1 : 0] || source;
}
