import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { repairMermaidSource } from '../../utils/mermaid';
import { MermaidBlock } from './MermaidBlock';

const mermaidMock = vi.hoisted(() => ({
  initialize: vi.fn(),
  render: vi.fn(),
}));

vi.mock('mermaid', () => ({
  default: mermaidMock,
}));

describe('MermaidBlock', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mermaidMock.render.mockResolvedValue({
      svg: '<svg><script>alert(1)</script><g onclick="alert(2)"><text>OK</text></g></svg>',
    });
  });

  it('shows a visible loading state, then renders sanitized SVG', async () => {
    const { container } = render(<MermaidBlock text="flowchart TD\nA --> B" />);

    expect(screen.getByTestId('mermaid-loading')).toBeTruthy();

    await waitFor(() => {
      expect(container.querySelector('svg')).toBeTruthy();
    });

    expect(container.querySelector('script')).toBeNull();
    expect(container.querySelector('[onclick]')).toBeNull();
    expect(container.textContent).toContain('OK');
  });

  it('removes foreignObject from diagrams and uses SVG labels', async () => {
    mermaidMock.render.mockResolvedValue({ svg:'<svg><foreignObject><div>untrusted HTML</div></foreignObject><text>Safe SVG</text></svg>' });
    const { container } = render(<MermaidBlock text="flowchart TD\nA --> B" />);
    await waitFor(() => expect(container.textContent).toContain('Safe SVG'));
    expect(container.querySelector('foreignObject')).toBeNull();
    expect(mermaidMock.initialize).toHaveBeenCalledWith(expect.objectContaining({ flowchart:expect.objectContaining({ htmlLabels:false }) }));
  });

  it('can reveal and copy the original diagram source', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText },
      configurable: true,
    });

    const source = 'sequenceDiagram\nMVC->>BAL: CreateBulkLetter';
    const { container } = render(<MermaidBlock text={source} />);

    await waitFor(() => {
      expect(container.querySelector('svg')).toBeTruthy();
    });

    fireEvent.click(screen.getByRole('button', { name: /afficher la source mermaid/i }));
    expect(container.querySelector('pre')?.textContent).toBe(source);

    fireEvent.click(screen.getByRole('button', { name: /copier la source mermaid/i }));
    expect(writeText).toHaveBeenCalledWith(source);
  });

  it('can download the rendered diagram as an SVG file', async () => {
    const createObjectURL = vi.fn((blob: Blob) => {
      void blob;
      return 'blob:code-explorer-diagram';
    });
    const revokeObjectURL = vi.fn();
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
    Object.defineProperty(URL, 'createObjectURL', {
      value: createObjectURL,
      configurable: true,
    });
    Object.defineProperty(URL, 'revokeObjectURL', {
      value: revokeObjectURL,
      configurable: true,
    });

    const { container } = render(<MermaidBlock text="flowchart TD\nA --> B" />);

    await waitFor(() => {
      expect(container.querySelector('svg')).toBeTruthy();
    });

    fireEvent.click(screen.getByRole('button', { name: /télécharger le diagramme mermaid/i }));

    expect(click).toHaveBeenCalled();
    expect(createObjectURL).toHaveBeenCalledTimes(1);
    expect(revokeObjectURL).toHaveBeenCalledWith('blob:code-explorer-diagram');

    const blob = createObjectURL.mock.calls[0][0];
    const svgText = await blob.text();
    expect(svgText).toContain('<?xml version="1.0" encoding="UTF-8"?>');
    expect(svgText).toContain('xmlns="http://www.w3.org/2000/svg"');
    expect(svgText).not.toContain('<script>');

    click.mockRestore();
  });

  it('can open rendered diagrams in a larger modal', async () => {
    render(<MermaidBlock text="flowchart TD\nA --> B" />);

    await waitFor(() => {
      expect(screen.getByRole('button', { name: /agrandir le diagramme mermaid/i })).toBeTruthy();
    });

    fireEvent.click(screen.getByRole('button', { name: /agrandir le diagramme mermaid/i }));

    expect(screen.getByRole('dialog', { name: /diagramme mermaid agrandi/i })).toBeTruthy();

    fireEvent.keyDown(document, { key: 'Escape' });

    await waitFor(() => {
      expect(screen.queryByRole('dialog', { name: /diagramme mermaid agrandi/i })).toBeNull();
    });
  });

  it('can detach rendered diagrams into a separate window', async () => {
    const write = vi.fn();
    const close = vi.fn();
    const focus = vi.fn();
    const open = vi.spyOn(window, 'open').mockReturnValue({
      document: { write, close },
      focus,
    } as unknown as Window);

    const { container } = render(<MermaidBlock text="flowchart TD\nA --> B" />);

    await waitFor(() => {
      expect(container.querySelector('svg')).toBeTruthy();
    });

    fireEvent.click(screen.getByRole('button', { name: /détacher le diagramme mermaid/i }));

    expect(open).toHaveBeenCalledWith('', 'code-explorer-mermaid-diagram', 'popup,width=1280,height=900');
    expect(write).toHaveBeenCalledWith(expect.stringContaining('Code Explorer - Diagramme Mermaid'));
    expect(write).toHaveBeenCalledWith(expect.stringContaining('<svg xmlns="http://www.w3.org/2000/svg"'));
    expect(write).toHaveBeenCalledWith(expect.stringContaining('flowchart TD'));
    expect(close).toHaveBeenCalled();
    expect(focus).toHaveBeenCalled();

    open.mockRestore();
  });

  it('keeps the source visible when Mermaid cannot render the graph', async () => {
    mermaidMock.render.mockRejectedValue(new Error('Parse error'));

    const source = 'flowchart TD\nA -- B';
    const { container } = render(<MermaidBlock text={source} />);

    await waitFor(() => {
      expect(screen.getByText('Rendu Mermaid impossible')).toBeTruthy();
    });

    expect(screen.getByText('Parse error')).toBeTruthy();
    expect(container.querySelector('pre')?.textContent).toBe(source);
  });

  it('uses a lightweight SVG fallback for large flowcharts', async () => {
    const source = [
      'flowchart TD',
      'A[Code metier:<br/>TraceLogger.Info/Error/BeginMethodScope] --> B[Selection utilisateurs]',
      'B --> C[Customers]',
      'B --> D[Dossiers]',
      'B --> E[Fournisseurs]',
      'C --> F[Preparation lettre]',
      'D --> G[Validation dossier]',
      'E --> H[Controle fournisseur]',
      'F --> I[Generation document]',
      'G --> I',
      'H --> I',
      'I --> J[Mail merge]',
      'J --> K[Sauvegarde PDF]',
      'K --> L[Historisation]',
      'L --> M[Fin]',
    ].join('\n');

    const { container } = render(<MermaidBlock text={source} />);

    await waitFor(() => {
      expect(container.querySelector('svg')).toBeTruthy();
    });

    expect(mermaidMock.render).not.toHaveBeenCalled();
    expect(container.textContent).toContain('Selection utilisateurs');
    const labels = Array.from(container.querySelectorAll('.mermaid-canvas svg text')).map(
      (node) => node.textContent ?? ''
    );
    expect(labels).toContain('Code metier:');
    expect(labels.join('')).toContain('TraceLogger.Info/Error/BeginMethodScope');
    expect(container.querySelector('.mermaid-canvas svg title')?.textContent).toContain(
      'Code metier: / TraceLogger.Info/Error/BeginMethodScope'
    );
    const textYValues = Array.from(container.querySelectorAll('.mermaid-canvas svg text')).map(
      (node) => Number(node.getAttribute('y'))
    );
    expect(textYValues.length).toBeGreaterThan(0);
    expect(textYValues.every((value) => Number.isFinite(value) && Math.abs(value) <= 20)).toBe(
      true
    );
  });
});

describe('repairMermaidSource', () => {
  it('quotes flowchart labels that contain punctuation known to break Mermaid parsing', () => {
    const repaired = repairMermaidSource(
      [
        'flowchart TD',
        'G --> H[CreateLetter(...,)]',
        'H --> I[Validation sans sauvegarde]',
      ].join('\n')
    );

    expect(repaired).toContain('G --> H["CreateLetter(...,)"]');
    expect(repaired).toContain('H --> I[Validation sans sauvegarde]');
  });

  it('keeps existing flowchart shape syntax untouched', () => {
    const repaired = repairMermaidSource(
      ['flowchart TD', 'A[(Base de donnees)] --> B{{Decision}}', 'C[[Sous-processus]] --> D'].join(
        '\n'
      )
    );

    expect(repaired).toContain('A[(Base de donnees)] --> B{{Decision}}');
    expect(repaired).toContain('C[[Sous-processus]] --> D');
  });

  it('removes empty edge labels emitted by LLMs before rendering', () => {
    const repaired = repairMermaidSource(
      [
        'flowchart TD',
        'B -->|| C["Selection des produits"]',
        'B -->|Non| D["Groupe complet"]',
      ].join('\n')
    );

    expect(repaired).toContain('B --> C["Selection des produits"]');
    expect(repaired).toContain('B -->|Non| D["Groupe complet"]');
    expect(repaired).not.toContain('-->||');
  });
});
