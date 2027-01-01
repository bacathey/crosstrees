// How a setup step talks to the wizard's footer navigation. Step pages do
// not render their own Continue buttons — the footer's Back/Next carry the
// operator — so a step instead reports whether Next may carry the operator
// past it (ready), an explanation for when it may not (hint), and any side
// effects to persist at the moment of passing (onAdvance).
export type StepControl = {
  ready: boolean;
  hint?: string;
  onAdvance?: () => void;
};

export type OnControl = (control: StepControl | null) => void;